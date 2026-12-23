//! Cells of one VPN circuit: framing, sequence numbers, pacing, cover and traffic metrics.
use crate::vpn::{
    CoverFrameMeta, PaddedCell, ScheduledFrame, VpnFrameBuildError, VpnFrameIoError, VpnOverlay,
    VpnPacer, VpnSession, VpnSessionStateError, read_frame as read_padded_frame, read_frame_into,
    schedule_frames, send_scheduled_frames, write_frame as write_padded_frame,
};
use iroha_data_model::soranet::vpn::{
    VPN_CELL_LEN, VpnCellClassV1, VpnCellFlagsV1, VpnCellV1, VpnCellViewV1, VpnFlowLabelV1,
    VpnPaddedCellV1,
};
use rand::{TryRng as _, rngs::SysRng};
use std::{fmt, sync::Arc};
use tokio::io::{AsyncRead, AsyncWrite};
/// Batch parameters for building data-class VPN frames.
#[derive(Clone)]
pub struct VpnDataFrameBatch<'a> {
    /// Circuit identifier carried by the frames.
    pub circuit_id: [u8; 16],
    /// Flow label that tags the frames.
    pub flow_label: VpnFlowLabelV1,
    /// Sequence number assigned to the first payload.
    pub start_sequence: u64,
    /// Acknowledgement number to include on each frame.
    pub ack: u64,
    /// Flags applied to each generated frame.
    pub flags: VpnCellFlagsV1,
    /// Payloads to emit as data-class frames.
    pub payloads: &'a [Vec<u8>],
}
impl fmt::Debug for VpnDataFrameBatch<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VpnDataFrameBatch")
            .field("circuit_id", &"<redacted>")
            .field("flow_label", &"<redacted>")
            .field("start_sequence", &self.start_sequence)
            .field("ack", &self.ack)
            .field("flags", &self.flags)
            .field("payload_count", &self.payloads.len())
            .finish()
    }
}
/// Lightweight adapter that wires a VPN session and overlay into async IO.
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
    /// Access the underlying VPN session state.
    pub fn session(&self) -> &VpnSession {
        &self.session
    }
    /// Record bytes observed on the ingress side of the tunnel.
    pub fn record_ingress(&self, bytes: u64) {
        self.session.record_ingress(bytes, false);
    }
    /// Record bytes observed on the egress side of the tunnel.
    pub fn record_egress(&self, bytes: u64) {
        self.session.record_egress(bytes, false);
    }
    /// Record a counted ingress frame without parsing (counts both frame and bytes).
    pub fn record_ingress_frame_count(&self, bytes: u64, is_cover: bool) {
        self.session
            .metrics()
            .record_vpn_frame_ingress_count(1, is_cover);
        self.session.record_ingress(bytes, is_cover);
    }
    /// Record a counted egress frame without parsing (counts both frame and bytes).
    pub fn record_egress_frame_count(&self, bytes: u64, is_cover: bool) {
        self.session
            .metrics()
            .record_vpn_frame_egress_count(1, is_cover);
        self.session.record_egress(bytes, is_cover);
    }
    /// Pad an egress VPN cell without mutating sequence or accounting state.
    ///
    /// Callers must use [`Self::write_egress_frame`] when the frame is intended
    /// for transmission. Encoding alone is deliberately side-effect free so a
    /// failed or abandoned write cannot become billable usage.
    pub fn encode_egress_cell(&self, cell: VpnCellV1) -> Result<PaddedCell, VpnFrameBuildError> {
        self.overlay.pad_cell(cell)
    }
    /// Build and pad a data cell without mutating sequence or accounting state.
    pub fn encapsulate_data_cell(
        &self,
        circuit_id: [u8; 16],
        flow_label: VpnFlowLabelV1,
        sequence: u64,
        ack: u64,
        flags: VpnCellFlagsV1,
        payload: Vec<u8>,
    ) -> Result<PaddedCell, VpnFrameBuildError> {
        let cell = self
            .overlay
            .data_cell(circuit_id, flow_label, sequence, ack, flags, payload)?;
        self.encode_egress_cell(cell)
    }
    /// Parse and account for an ingress VPN frame, returning the parsed cell on success.
    pub fn record_frame_ingress(
        &self,
        frame: &[u8],
    ) -> Result<iroha_data_model::soranet::vpn::VpnCellV1, VpnSessionStateError> {
        self.session.record_frame_ingress(&self.overlay, frame)
    }
    /// Parse and account for an egress VPN frame, returning the parsed cell on success.
    pub fn record_frame_egress(
        &self,
        frame: &[u8],
    ) -> Result<iroha_data_model::soranet::vpn::VpnCellV1, VpnSessionStateError> {
        self.session.record_frame_egress(&self.overlay, frame)
    }
    /// Read, parse, and account for an ingress VPN frame from an async reader.
    pub async fn read_ingress_frame<R: AsyncRead + Unpin>(
        &self,
        reader: &mut R,
    ) -> Result<VpnCellV1, VpnFrameIoError> {
        let cell = read_padded_frame(&self.overlay, reader).await?;
        self.session.record_ingress_sequence(cell.header.sequence)?;
        self.session.record_parsed_ingress(&cell);
        Ok(cell)
    }
    /// Read an ingress frame and bind its routing metadata to the authenticated session.
    ///
    /// The circuit and flow label are checked before sequence or accounting
    /// state is committed, so a confused-deputy frame cannot consume another
    /// session's counters.
    pub async fn read_bound_ingress_frame<R: AsyncRead + Unpin>(
        &self,
        reader: &mut R,
        expected_circuit_id: [u8; 16],
        expected_flow_label: VpnFlowLabelV1,
    ) -> Result<VpnCellV1, VpnFrameIoError> {
        let mut frame = VpnPaddedCellV1::zeroed();
        self.read_bound_ingress_into(reader, &mut frame, expected_circuit_id, expected_flow_label)
            .await
            .map(VpnCellV1::from)
    }
    /// Read a cell into the caller's buffer and check its session binding before accounting.
    pub(crate) async fn read_bound_ingress_into<'a, R: AsyncRead + Unpin>(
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
    /// Pad, write, and account for an egress VPN frame to an async writer.
    pub async fn write_egress_frame<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        cell: VpnCellV1,
    ) -> Result<(), VpnFrameIoError> {
        let sequence = cell.header.sequence;
        let class = cell.header.class;
        let payload_len = cell.payload.len() as u64;
        let padded = self.encode_egress_cell(cell)?;
        // Commit before I/O so an ambiguous partial write can never make the
        // same direction-wide sequence reusable.
        self.session.record_egress_sequence(sequence)?;
        write_padded_frame(writer, &padded).await?;
        self.session.record_classified_egress(class, payload_len);
        Ok(())
    }
    /// Encode and send a sequence of data payloads as VPN data cells.
    ///
    /// This helper is intended for tunnel bridges: it builds data-class cells with the
    /// supplied identifiers and uses the adapter for accounting.
    pub async fn send_data_frames<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        batch: VpnDataFrameBatch<'_>,
    ) -> Result<(), VpnFrameIoError> {
        let frame_count = u64::try_from(batch.payloads.len())
            .map_err(|_| VpnFrameBuildError::SequenceExhausted)?;
        batch
            .start_sequence
            .checked_add(frame_count)
            .ok_or(VpnFrameBuildError::SequenceExhausted)?;
        for (idx, payload) in batch.payloads.iter().enumerate() {
            let offset = u64::try_from(idx).map_err(|_| VpnFrameBuildError::SequenceExhausted)?;
            let sequence = batch
                .start_sequence
                .checked_add(offset)
                .ok_or(VpnFrameBuildError::SequenceExhausted)?;
            let cell = self.overlay.data_cell(
                batch.circuit_id,
                batch.flow_label,
                sequence,
                batch.ack,
                batch.flags,
                payload.clone(),
            )?;
            self.write_egress_frame(writer, cell).await?;
        }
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
    ack: u64,
    flags: VpnCellFlagsV1,
    cover_flags: VpnCellFlagsV1,
    cover_seed: [u8; 32],
    pacer: VpnPacer,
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
            ack: 0,
            flags: VpnCellFlagsV1::new(false, false, false, false),
            cover_flags: VpnCellFlagsV1::new(true, false, false, false),
            cover_seed: random_cover_seed()?,
            pacer,
        })
    }
    /// Update the ACK value propagated on subsequent frames.
    pub fn set_ack(&mut self, ack: u64) {
        self.ack = ack;
    }
    /// Override the data-frame flags used for future cells.
    pub fn set_flags(&mut self, flags: VpnCellFlagsV1) {
        self.flags = flags;
    }
    /// Update the seed used for cover scheduling.
    ///
    /// # Errors
    /// Returns an error when `seed` is all zero.
    pub fn set_cover_seed(&mut self, seed: [u8; 32]) -> Result<(), VpnFrameBuildError> {
        if seed.iter().all(|byte| *byte == 0) {
            return Err(VpnFrameBuildError::InvalidCoverSeed);
        }
        self.clear_cover_seed();
        self.cover_seed = seed;
        Ok(())
    }
    /// Return the underlying adapter.
    pub fn adapter(&self) -> &VpnAdapter {
        &self.adapter
    }
    /// Maximum payload supported by a single VPN data cell.
    pub fn max_payload_len(&self) -> usize {
        VpnCellV1::max_payload_len()
    }
    /// Send a batch of payloads as data frames, pacing and injecting cover as configured.
    pub async fn send_payloads<W: AsyncWrite + Unpin>(
        &mut self,
        writer: &mut W,
        payloads: &[Vec<u8>],
    ) -> Result<VpnBridgeSendOutcome, VpnFrameIoError> {
        self.send_chunks(writer, payloads.iter().map(Vec::as_slice))
            .await
    }
    fn cover_meta(&self) -> CoverFrameMeta {
        CoverFrameMeta {
            circuit_id: self.circuit_id,
            flow_label: self.flow_label,
            ack: self.ack,
            flags: self.cover_flags,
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
            self.ack,
            self.flags,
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
        send_scheduled_frames(&schedule, writer, self.adapter.session(), &mut self.pacer).await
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
                self.ack,
                self.flags,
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
        send_scheduled_frames(&schedule, writer, self.adapter.session(), &mut self.pacer).await?;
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
    use crate::metrics::Metrics;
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
    fn bridge_draws_nonzero_cover_seed_and_rejects_inert_override() {
        let metrics = Arc::new(Metrics::new());
        let overlay = VpnOverlay::from_config(Default::default());
        let session = VpnSession::from_parts(Arc::clone(&metrics));
        let adapter = VpnAdapter::new(session, overlay);
        let circuit_id = [0xA5; 16];
        let flow_label = VpnFlowLabelV1::from_u32(0x1234).expect("flow label");
        let mut bridge =
            VpnBridge::new(adapter, circuit_id, flow_label).expect("random cover seed");
        assert_ne!([0u8; 32], bridge.cover_seed);
        assert!(matches!(
            bridge.set_cover_seed([0; 32]),
            Err(VpnFrameBuildError::InvalidCoverSeed)
        ));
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

    #[test]
    fn data_batch_debug_redacts_identifiers_and_payloads() {
        let payloads = [vec![0xA5; 4]];
        let batch = VpnDataFrameBatch {
            circuit_id: [0xA5; 16],
            flow_label: VpnFlowLabelV1::from_u32(1).expect("flow label"),
            start_sequence: 1,
            ack: 0,
            flags: VpnCellFlagsV1::new(false, false, false, false),
            payloads: &payloads,
        };
        let rendered = format!("{batch:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(rendered.contains("payload_count: 1"));
        assert!(!rendered.contains("165, 165"));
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
            .send_payloads(&mut writer, &[vec![0xAA]])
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
            .map(|frame| bridge.adapter().overlay().parse_frame(frame).expect("cell"))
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
            .send_payloads(&mut writer, &[vec![0xAA]])
            .await
            .expect_err("fixture writer must fail after a partial frame");
        assert_eq!(writer.written, 16);
        assert_eq!(bridge.next_sequence, 1, "failed batch must stay burned");
        assert_eq!(metrics.snapshot().vpn_egress_frames, 0);

        let mut sink = tokio::io::sink();
        bridge
            .send_payloads(&mut sink, &[vec![0xBB]])
            .await
            .expect("the next fresh sequence remains usable");
        assert_eq!(bridge.next_sequence, 2);
        assert_eq!(metrics.snapshot().vpn_egress_frames, 1);
    }

    #[test]
    fn adapter_encoding_is_side_effect_free() {
        let metrics = Arc::new(Metrics::new());
        metrics.set_vpn_meter_labels("vpn.session", "vpn.egress.bytes");
        let overlay = VpnOverlay::from_config(Default::default());
        let session = VpnSession::from_parts(Arc::clone(&metrics));
        let adapter = VpnAdapter::new(session, overlay);
        let padding_budget_ms = adapter.overlay().config().padding_budget_ms;
        let header = VpnCellHeaderV1 {
            version: 1,
            class: VpnCellClassV1::Cover,
            flags: VpnCellFlagsV1::new(true, false, false, false),
            circuit_id: [0x33; 16],
            flow_label: VpnFlowLabelV1::from_u32(1).expect("flow label"),
            sequence: 1,
            ack: 0,
            padding_budget_ms,
            payload_len: 0,
        };
        let cell = VpnCellV1 {
            header,
            payload: vec![0xAB; 5],
        };
        let _ = adapter
            .encode_egress_cell(cell)
            .expect("encoded cover cell");
        let snapshot = metrics.snapshot();
        assert_eq!(0, snapshot.vpn_frames);
        assert_eq!(0, snapshot.vpn_egress_frames);
        assert_eq!(0, snapshot.vpn_cover_frames);
        assert_eq!(0, snapshot.vpn_cover_bytes);
        assert_eq!(0, snapshot.vpn_cover_egress_bytes);
        assert_eq!(0, snapshot.vpn_data_bytes);
        assert_eq!(0, snapshot.vpn_data_egress_bytes);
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
            .encode_egress_cell(cell)
            .expect("valid foreign frame");
        let (mut writer, mut reader) = tokio::io::duplex(2_048);
        write_padded_frame(&mut writer, &padded)
            .await
            .expect("write foreign frame");
        let error = adapter
            .read_bound_ingress_frame(&mut reader, [0x45; 16], flow)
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
