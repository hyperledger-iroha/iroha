//! Cells of one VPN circuit: framing, sequence numbers, pacing, cover and traffic metrics.
use crate::vpn::{
    CoverFrameMeta, ScheduledFrame, VpnFrameBuildError, VpnFrameIoError, VpnOverlay, VpnPacer,
    VpnSession, read_frame_into, schedule_frames, send_scheduled_frames,
    write_frame as write_padded_frame,
};
use iroha_data_model::soranet::vpn::{
    VPN_CELL_LEN, VpnCellClassV1, VpnCellFlagsV1, VpnCellV1, VpnCellViewV1, VpnFlowLabelV1,
    VpnPaddedCellV1,
};
use rand::{TryRng as _, rngs::SysRng};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
/// Reads and writes the cells of one circuit, and counts each cell that crossed completely.
#[derive(Debug, Clone)]
pub struct VpnAdapter {
    session: VpnSession,
    overlay: Arc<VpnOverlay>,
}
impl VpnAdapter {
    /// Create a new adapter over the given session and overlay.
    pub fn new(session: VpnSession, overlay: impl Into<Arc<VpnOverlay>>) -> Self {
        Self {
            session,
            overlay: overlay.into(),
        }
    }
    /// Access the overlay used for padding and framing.
    pub fn overlay(&self) -> &VpnOverlay {
        self.overlay.as_ref()
    }
    /// Read a cell into the caller's buffer and check its session binding before accounting.
    ///
    /// The circuit and flow label are checked before sequence or accounting state is committed, so
    /// a cell of another session cannot use up a sequence number of this one.
    ///
    /// # Errors
    /// Returns an error when the stream ends within a cell, or when the cell is malformed, belongs
    /// to another session or repeats a sequence number.
    pub async fn read_bound_ingress_into<'a, R: AsyncRead + Unpin>(
        &self,
        reader: &mut R,
        frame: &'a mut VpnPaddedCellV1,
        expected_circuit_id: [u8; 16],
        expected_flow_label: VpnFlowLabelV1,
    ) -> Result<VpnCellViewV1<'a>, VpnFrameIoError> {
        let cell = read_frame_into(&self.overlay, reader, frame).await?;
        if cell.header.circuit_id != expected_circuit_id
            || cell.header.flow_label != expected_flow_label
        {
            return Err(VpnFrameIoError::SessionBindingMismatch);
        }
        self.session.record_ingress_sequence(cell.header.sequence)?;
        self.session
            .record_classified_ingress(cell.header.class, u64::from(cell.header.payload_len));
        Ok(cell)
    }
    /// Pad and write a cell, and account for it once it is written.
    async fn write_egress_frame<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        cell: VpnCellV1,
    ) -> Result<(), VpnFrameIoError> {
        let sequence = cell.header.sequence;
        let class = cell.header.class;
        let payload_len = cell.payload.len() as u64;
        let padded = self.overlay.pad_cell(cell)?;
        // Commit before I/O so an ambiguous partial write can never make the
        // same direction-wide sequence reusable.
        self.session.record_egress_sequence(sequence)?;
        write_padded_frame(writer, &padded).await?;
        self.session.record_classified_egress(class, payload_len);
        Ok(())
    }
}
/// Outcome of a bridge send operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VpnBridgeSendOutcome {
    /// Number of user data frames emitted.
    pub data_frames: usize,
    /// Number of cover frames emitted.
    pub cover_frames: usize,
}
/// Helper that owns circuit identifiers and sequences for a tunnel bridge.
pub struct VpnBridge {
    adapter: VpnAdapter,
    circuit_id: [u8; 16],
    flow_label: VpnFlowLabelV1,
    next_sequence: u64,
    cover_seed: [u8; 32],
    pacer: VpnPacer,
}
/// The tunnel stream is reliable, so its cells acknowledge nothing.
const ACK: u64 = 0;

/// Flags of data and control cells.
fn traffic_flags() -> VpnCellFlagsV1 {
    VpnCellFlagsV1::new(false, false, false, false)
}

fn random_cover_seed() -> Result<[u8; 32], VpnFrameBuildError> {
    let mut seed = zeroize::Zeroizing::new([0u8; 32]);
    SysRng
        .try_fill_bytes(seed.as_mut())
        .map_err(|_| VpnFrameBuildError::CoverRandomnessUnavailable)?;
    if seed.iter().all(|byte| *byte == 0) {
        return Err(VpnFrameBuildError::CoverRandomnessUnavailable);
    }
    Ok(*seed)
}

fn derive_cover_batch_seed(
    master_seed: &[u8; 32],
    circuit_id: &[u8; 16],
    flow_label: VpnFlowLabelV1,
    start_sequence: u64,
    payload_count: usize,
) -> Result<[u8; 32], VpnFrameBuildError> {
    let payload_count =
        u64::try_from(payload_count).map_err(|_| VpnFrameBuildError::SequenceExhausted)?;
    let mut hasher = blake3::Hasher::new_keyed(master_seed);
    hasher.update(b"iroha.soranet.vpn.cover-batch.v1\0");
    hasher.update(circuit_id);
    hasher.update(&flow_label.to_u32().to_be_bytes());
    hasher.update(&start_sequence.to_be_bytes());
    hasher.update(&payload_count.to_be_bytes());
    let mut digest = hasher.finalize();
    let mut seed = *digest.as_bytes();
    zeroize::Zeroize::zeroize(&mut digest);
    zeroize::Zeroize::zeroize(&mut hasher);
    if seed.iter().all(|byte| *byte == 0) {
        zeroize::Zeroize::zeroize(&mut seed);
        return Err(VpnFrameBuildError::CoverRandomnessUnavailable);
    }
    Ok(seed)
}
impl VpnBridge {
    fn clear_cover_seed(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.cover_seed);
    }

    /// Construct a new bridge bound to a circuit and flow label.
    ///
    /// # Errors
    /// Returns an error when the operating system cannot provide a nonzero
    /// cover-scheduling seed.
    pub fn new(
        adapter: VpnAdapter,
        circuit_id: [u8; 16],
        flow_label: VpnFlowLabelV1,
    ) -> Result<Self, VpnFrameBuildError> {
        let config = adapter.overlay().config();
        let pacer = VpnPacer::new(config.egress_rate_bytes_per_sec, config.egress_burst_bytes);
        Ok(Self {
            adapter,
            circuit_id,
            flow_label,
            next_sequence: 0,
            cover_seed: random_cover_seed()?,
            pacer,
        })
    }
    fn cover_meta(&self) -> CoverFrameMeta {
        CoverFrameMeta {
            circuit_id: self.circuit_id,
            flow_label: self.flow_label,
            ack: ACK,
            flags: VpnCellFlagsV1::new(true, false, false, false),
            start_sequence: self.next_sequence,
        }
    }
    /// Reserve the next sequence before any I/O, so that a failed write never frees it again.
    fn take_sequence(&mut self) -> Result<u64, VpnFrameBuildError> {
        let sequence = self.next_sequence;
        self.next_sequence = sequence
            .checked_add(1)
            .ok_or(VpnFrameBuildError::SequenceExhausted)?;
        Ok(sequence)
    }
    /// Send one control cell.
    ///
    /// # Errors
    /// Returns an error when the payload does not fit one cell or the write fails.
    pub async fn send_control<W: AsyncWrite + Unpin>(
        &mut self,
        writer: &mut W,
        payload: Vec<u8>,
    ) -> Result<(), VpnFrameIoError> {
        let mut cell = self.adapter.overlay().data_cell(
            self.circuit_id,
            self.flow_label,
            self.next_sequence,
            ACK,
            traffic_flags(),
            payload,
        )?;
        cell.header.class = VpnCellClassV1::Control;
        self.take_sequence()?;
        self.pacer.admit(VPN_CELL_LEN as u64).await;
        self.adapter.write_egress_frame(writer, cell).await
    }
    /// Send one cover cell.
    ///
    /// # Errors
    /// Returns an error when the sequence is exhausted or the write fails.
    pub async fn send_cover<W: AsyncWrite + Unpin>(
        &mut self,
        writer: &mut W,
    ) -> Result<(), VpnFrameIoError> {
        let meta = self.cover_meta();
        let frame = self
            .adapter
            .overlay()
            .cover_frame(&meta, meta.start_sequence)?;
        let schedule = [ScheduledFrame {
            frame: frame.frame,
            payload_len: frame.payload_len,
            sequence: self.take_sequence()?,
            is_cover: true,
        }];
        send_scheduled_frames(&schedule, writer, &self.adapter.session, &mut self.pacer).await
    }
    /// Fragment and send a single buffer as one or more data frames.
    pub async fn send_buffer<W: AsyncWrite + Unpin>(
        &mut self,
        writer: &mut W,
        buffer: &[u8],
    ) -> Result<VpnBridgeSendOutcome, VpnFrameIoError> {
        self.send_chunks(writer, buffer.chunks(VpnCellV1::max_payload_len()))
            .await
    }
    async fn send_chunks<'a, W: AsyncWrite + Unpin>(
        &mut self,
        writer: &mut W,
        chunks: impl ExactSizeIterator<Item = &'a [u8]>,
    ) -> Result<VpnBridgeSendOutcome, VpnFrameIoError> {
        let data_frames = chunks.len();
        if data_frames == 0 {
            return Ok(VpnBridgeSendOutcome {
                data_frames: 0,
                cover_frames: 0,
            });
        }
        let start_sequence = self.next_sequence;
        let overlay = self.adapter.overlay();
        let mut data_cells = Vec::with_capacity(data_frames);
        for chunk in chunks {
            data_cells.push(overlay.data_cell(
                self.circuit_id,
                self.flow_label,
                0,
                ACK,
                traffic_flags(),
                chunk.to_vec(),
            )?);
        }
        let cover_meta = self.cover_meta();
        let mut batch_seed = derive_cover_batch_seed(
            &self.cover_seed,
            &self.circuit_id,
            self.flow_label,
            start_sequence,
            data_frames,
        )?;
        let schedule_result = schedule_frames(overlay, data_cells, cover_meta, batch_seed);
        zeroize::Zeroize::zeroize(&mut batch_seed);
        let schedule = schedule_result.map_err(VpnFrameIoError::Build)?;
        // Each data cell occupies exactly one non-cover slot in the schedule.
        let cover_frames = schedule.len() - data_frames;
        let frame_count =
            u64::try_from(schedule.len()).map_err(|_| VpnFrameBuildError::SequenceExhausted)?;
        let next_sequence = start_sequence
            .checked_add(frame_count)
            .ok_or(VpnFrameBuildError::SequenceExhausted)?;
        // Burn the whole batch before the first write. Any I/O error is
        // ambiguous about how much reached the peer, so retrying from the old
        // sequence would violate the direction-wide replay invariant.
        self.next_sequence = next_sequence;
        send_scheduled_frames(&schedule, writer, &self.adapter.session, &mut self.pacer).await?;
        Ok(VpnBridgeSendOutcome {
            data_frames,
            cover_frames,
        })
    }
}
impl Drop for VpnBridge {
    fn drop(&mut self) {
        self.clear_cover_seed();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{metrics::Metrics, vpn::VpnSessionStateError};
    use iroha_data_model::soranet::vpn::VpnCellHeaderV1;
    use std::{
        io,
        pin::Pin,
        sync::Arc,
        task::{Context, Poll},
    };

    struct PartialFailWriter {
        prefix_bytes: usize,
        written: usize,
    }

    impl AsyncWrite for PartialFailWriter {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _context: &mut Context<'_>,
            buffer: &[u8],
        ) -> Poll<io::Result<usize>> {
            if self.written == 0 {
                let written = self.prefix_bytes.min(buffer.len());
                self.written = written;
                return Poll::Ready(Ok(written));
            }
            Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "fixture write failure after a partial frame",
            )))
        }

        fn poll_flush(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn bridge_draws_a_nonzero_cover_seed_and_can_clear_it() {
        let metrics = Arc::new(Metrics::new());
        let overlay = VpnOverlay::from_config(Default::default());
        let session = VpnSession::from_parts(Arc::clone(&metrics));
        let adapter = VpnAdapter::new(session, overlay);
        let circuit_id = [0xA5; 16];
        let flow_label = VpnFlowLabelV1::from_u32(0x1234).expect("flow label");
        let mut bridge =
            VpnBridge::new(adapter, circuit_id, flow_label).expect("random cover seed");
        assert_ne!([0u8; 32], bridge.cover_seed);
        bridge.clear_cover_seed();
        assert_eq!([0u8; 32], bridge.cover_seed);
    }

    #[test]
    fn cover_batch_seed_binds_sequence_and_session_metadata() {
        let master = [0xA5; 32];
        let circuit = [0x5A; 16];
        let flow = VpnFlowLabelV1::from_u32(7).expect("flow label");
        let first =
            derive_cover_batch_seed(&master, &circuit, flow, 0, 1).expect("first cover batch seed");
        let second = derive_cover_batch_seed(&master, &circuit, flow, 1, 1)
            .expect("second cover batch seed");
        let other_circuit = derive_cover_batch_seed(&master, &[0x5B; 16], flow, 0, 1)
            .expect("other circuit cover seed");
        assert_ne!(first, second);
        assert_ne!(first, other_circuit);
        assert_ne!(first, [0; 32]);
    }

    #[tokio::test]
    async fn bridge_rejects_sequence_wrap_before_writing() {
        let metrics = Arc::new(Metrics::new());
        let overlay = VpnOverlay::from_config(Default::default());
        let session = VpnSession::from_parts(metrics);
        let adapter = VpnAdapter::new(session, overlay);
        let mut bridge = VpnBridge::new(
            adapter,
            [0xA5; 16],
            VpnFlowLabelV1::from_u32(1).expect("flow label"),
        )
        .expect("random cover seed");
        bridge.next_sequence = u64::MAX;
        let (mut writer, _reader) = tokio::io::duplex(VpnCellV1::max_payload_len());
        let error = bridge
            .send_buffer(&mut writer, &[0xAA])
            .await
            .expect_err("sequence wrap must fail");
        assert!(matches!(
            error,
            VpnFrameIoError::Build(VpnFrameBuildError::SequenceExhausted)
        ));
        assert_eq!(u64::MAX, bridge.next_sequence);
    }

    #[tokio::test]
    async fn control_and_cover_cells_share_the_direction_wide_sequence() {
        let metrics = Arc::new(Metrics::new());
        let overlay = VpnOverlay::from_config(Default::default());
        let session = VpnSession::from_parts(Arc::clone(&metrics));
        let adapter = VpnAdapter::new(session, overlay);
        let flow_label = VpnFlowLabelV1::from_u32(1).expect("flow label");
        let mut bridge =
            VpnBridge::new(adapter, [0xA5; 16], flow_label).expect("random cover seed");
        let mut wire = Vec::new();
        bridge
            .send_control(&mut wire, b"terms".to_vec())
            .await
            .expect("control cell");
        bridge.send_cover(&mut wire).await.expect("cover cell");
        bridge
            .send_buffer(&mut wire, b"packet")
            .await
            .expect("data cell");
        let cells: Vec<_> = wire
            .chunks(VPN_CELL_LEN)
            .map(|frame| bridge.adapter.overlay().parse_frame(frame).expect("cell"))
            .collect();
        assert_eq!(
            cells
                .iter()
                .map(|cell| (
                    cell.header.class,
                    cell.header.sequence,
                    cell.payload.as_slice()
                ))
                .collect::<Vec<_>>(),
            [
                (VpnCellClassV1::Control, 0, b"terms".as_slice()),
                (VpnCellClassV1::Cover, 1, b"".as_slice()),
                (VpnCellClassV1::Data, 2, b"packet".as_slice()),
            ]
        );
        assert_eq!(metrics.snapshot().vpn_data_egress_bytes, 6);
        let oversized = vec![0; VpnCellV1::max_payload_len() + 1];
        assert!(bridge.send_control(&mut wire, oversized).await.is_err());
        assert_eq!(
            bridge.next_sequence, 3,
            "a refused payload uses no sequence"
        );
    }

    #[tokio::test]
    async fn bridge_burns_batch_sequence_before_a_partial_write_failure() {
        let metrics = Arc::new(Metrics::new());
        let mut config = crate::config::VpnConfig::default();
        config.cover.enabled = false;
        let overlay = VpnOverlay::from_config(config);
        let session = VpnSession::from_parts(Arc::clone(&metrics));
        let adapter = VpnAdapter::new(session, overlay);
        let mut bridge = VpnBridge::new(
            adapter,
            [0xA5; 16],
            VpnFlowLabelV1::from_u32(1).expect("flow label"),
        )
        .expect("random cover seed");
        let mut writer = PartialFailWriter {
            prefix_bytes: 16,
            written: 0,
        };

        bridge
            .send_buffer(&mut writer, &[0xAA])
            .await
            .expect_err("fixture writer must fail after a partial frame");
        assert_eq!(writer.written, 16);
        assert_eq!(bridge.next_sequence, 1, "failed batch must stay burned");
        assert_eq!(metrics.snapshot().vpn_egress_frames, 0);

        let mut sink = tokio::io::sink();
        bridge
            .send_buffer(&mut sink, &[0xBB])
            .await
            .expect("the next fresh sequence remains usable");
        assert_eq!(bridge.next_sequence, 2);
        assert_eq!(metrics.snapshot().vpn_egress_frames, 1);
    }

    #[tokio::test]
    async fn failed_frame_write_does_not_charge_but_burns_sequence() {
        let metrics = Arc::new(Metrics::new());
        metrics.set_vpn_meter_labels("vpn.session", "vpn.egress.bytes");
        let overlay = VpnOverlay::from_config(Default::default());
        let session = VpnSession::from_parts(Arc::clone(&metrics));
        let adapter = VpnAdapter::new(session, overlay);
        let cell = VpnCellV1 {
            header: VpnCellHeaderV1 {
                version: 1,
                class: VpnCellClassV1::Data,
                flags: VpnCellFlagsV1::new(false, false, false, false),
                circuit_id: [0x33; 16],
                flow_label: VpnFlowLabelV1::from_u32(1).expect("flow label"),
                sequence: 7,
                ack: 0,
                padding_budget_ms: adapter.overlay().config().padding_budget_ms,
                payload_len: 0,
            },
            payload: vec![0xAB; 5],
        };
        let (mut failed_writer, failed_reader) = tokio::io::duplex(1_024);
        drop(failed_reader);
        adapter
            .write_egress_frame(&mut failed_writer, cell.clone())
            .await
            .expect_err("closed writer peer must fail");
        let snapshot = metrics.snapshot();
        assert_eq!(0, snapshot.vpn_egress_frames);
        assert_eq!(0, snapshot.vpn_egress_bytes);

        let (mut writer, _reader) = tokio::io::duplex(2_048);
        adapter
            .write_egress_frame(&mut writer, cell.clone())
            .await
            .expect_err("an ambiguously written sequence must not be reusable");
        let mut next = cell;
        next.header.sequence = 8;
        adapter
            .write_egress_frame(&mut writer, next)
            .await
            .expect("the next sequence remains usable");
        let snapshot = metrics.snapshot();
        assert_eq!(1, snapshot.vpn_egress_frames);
        assert_eq!(5, snapshot.vpn_egress_bytes);
    }

    #[tokio::test]
    async fn bound_ingress_borrows_payload_and_accounts_only_for_accepted_sequences() {
        let metrics = Arc::new(Metrics::new());
        metrics.set_vpn_meter_labels("vpn.session", "vpn.egress.bytes");
        let overlay = VpnOverlay::from_config(Default::default());
        let session = VpnSession::from_parts(Arc::clone(&metrics));
        let adapter = VpnAdapter::new(session, overlay);
        let flow = VpnFlowLabelV1::from_u32(1).expect("flow label");
        let cell = VpnCellV1 {
            header: VpnCellHeaderV1 {
                version: 1,
                class: VpnCellClassV1::Data,
                flags: VpnCellFlagsV1::new(false, false, false, false),
                circuit_id: [0x44; 16],
                flow_label: flow,
                sequence: 3,
                ack: 0,
                padding_budget_ms: adapter.overlay().config().padding_budget_ms,
                payload_len: 0,
            },
            payload: vec![0xCD; 8],
        };
        let padded = adapter
            .overlay()
            .pad_cell(cell)
            .expect("valid foreign frame");
        let (mut writer, mut reader) = tokio::io::duplex(2_048);
        write_padded_frame(&mut writer, &padded)
            .await
            .expect("write foreign frame");
        let error = adapter
            .read_bound_ingress_into(
                &mut reader,
                &mut VpnPaddedCellV1::zeroed(),
                [0x45; 16],
                flow,
            )
            .await
            .expect_err("foreign circuit must fail closed");
        assert!(matches!(&error, VpnFrameIoError::SessionBindingMismatch));
        assert!(!error.to_string().contains("4444"));
        let snapshot = metrics.snapshot();
        assert_eq!(0, snapshot.vpn_ingress_frames);
        assert_eq!(0, snapshot.vpn_ingress_bytes);

        let mut frame = VpnPaddedCellV1::zeroed();
        let view = adapter
            .read_bound_ingress_into(&mut padded.frame.as_ref(), &mut frame, [0x44; 16], flow)
            .await
            .expect("accept the same sequence for the bound session");
        assert_eq!(view.payload, &[0xCD; 8]);
        let payload_ptr = view.payload.as_ptr();
        assert_eq!(
            payload_ptr,
            frame.as_ref()[VpnCellHeaderV1::serialized_len()..].as_ptr()
        );
        let replay = adapter
            .read_bound_ingress_into(&mut padded.frame.as_ref(), &mut frame, [0x44; 16], flow)
            .await
            .expect_err("reject previously accepted sequence");
        assert!(matches!(
            replay,
            VpnFrameIoError::SessionState(VpnSessionStateError::Cell(
                iroha_data_model::soranet::vpn::VpnCellError::NonMonotonicSequence {
                    last: 3,
                    actual: 3
                }
            ))
        ));
        let snapshot = metrics.snapshot();
        assert_eq!(1, snapshot.vpn_ingress_frames);
        assert_eq!(8, snapshot.vpn_ingress_bytes);
    }
}
