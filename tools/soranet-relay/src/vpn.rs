//! VPN cells: framing, sequence numbers, pacing, cover and traffic metrics.
//!
//! Nothing here is billed. `runtime::vpn_tunnel` owns metering, credit and receipts.
use crate::{
    config::{ConfigError, VPN_MAX_COVER_BURST_CELLS_V1, VpnConfig},
    metrics::Metrics,
    vpn_adapter::{VpnAdapter, VpnBridge},
};
use iroha_crypto::PublicKey;
use iroha_data_model::soranet::vpn::{
    VPN_CELL_LEN, VpnCellClassV1, VpnCellError, VpnCellFlagsV1, VpnCellHeaderV1, VpnCellV1,
    VpnCellViewV1, VpnCoverPlanEntryV1, VpnCoverScheduleV1, VpnFlowLabelV1, VpnPaddedCellV1,
};
use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::{Instant as TokioInstant, sleep_until},
};
/// Padded cell with the computed payload length retained for accounting.
pub struct PaddedCell {
    /// Fully padded fixed-length frame.
    pub frame: VpnPaddedCellV1,
    /// Unpadded payload length carried in the header.
    pub payload_len: u16,
}
impl fmt::Debug for PaddedCell {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PaddedCell")
            .field("frame", &"<redacted>")
            .field("payload_len", &self.payload_len)
            .finish()
    }
}
/// Errors surfaced when building frames from runtime configuration.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum VpnFrameBuildError {
    /// The configured cell size does not match the pinned layout.
    #[error("vpn cell size {actual}B does not match pinned length {expected}B")]
    CellSizeMismatch { expected: usize, actual: usize },
    /// Frame failed validation while being padded.
    #[error(transparent)]
    Cell(#[from] VpnCellError),
    /// Operating-system randomness was unavailable for cover scheduling.
    #[error("operating-system randomness is unavailable for VPN cover scheduling")]
    CoverRandomnessUnavailable,
    /// A caller attempted to install an inert cover-scheduling seed.
    #[error("VPN cover-scheduling seed must not be all zero")]
    InvalidCoverSeed,
    /// The directional frame sequence cannot advance without wrapping.
    #[error("VPN frame sequence space is exhausted")]
    SequenceExhausted,
}
/// Errors surfaced while reading or writing VPN frames.
#[derive(Debug, Error)]
pub enum VpnFrameIoError {
    /// I/O failure while reading or writing frame bytes.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// Frame could not be prepared due to invalid layout or config.
    #[error(transparent)]
    Build(#[from] VpnFrameBuildError),
    /// Frame failed validation during parsing.
    #[error(transparent)]
    Parse(#[from] VpnCellError),
    /// Per-session replay state is unavailable.
    #[error(transparent)]
    SessionState(#[from] VpnSessionStateError),
    /// Cell routing metadata did not match the authenticated VPN session.
    #[error("VPN cell does not match the authenticated session binding")]
    SessionBindingMismatch,
    /// Frame length did not match the pinned cell size.
    #[error("padded frame length {actual}B does not match expected {expected}B")]
    FrameLength { expected: usize, actual: usize },
}
/// Errors surfaced by mutable per-session replay state.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum VpnSessionStateError {
    /// Cell validation failed before its sequence could be committed.
    #[error(transparent)]
    Cell(#[from] VpnCellError),
    /// Replay state was poisoned and the session is permanently unavailable.
    #[error("VPN session replay state is unavailable")]
    StateUnavailable,
}
/// Cover frame metadata that stays constant across scheduled cover cells.
#[derive(Debug, Clone, Copy)]
pub struct CoverFrameMeta {
    /// Circuit identifier for the tunnel.
    pub circuit_id: [u8; 16],
    /// Flow label to stamp on cover cells.
    pub flow_label: VpnFlowLabelV1,
    /// Latest acknowledged sequence number.
    pub ack: u64,
    /// Flags propagated to cover frames (cover bit enforced).
    pub flags: VpnCellFlagsV1,
    /// Starting sequence number for scheduled cover frames.
    pub start_sequence: u64,
}
/// Frame in transmission order. [`VpnPacer`] decides when it is sent.
pub struct ScheduledFrame {
    /// Padded frame to emit.
    pub frame: VpnPaddedCellV1,
    /// Payload length carried by the frame.
    pub payload_len: u16,
    /// Direction-wide sequence reserved before the frame write begins.
    pub sequence: u64,
    /// Whether the scheduled frame is a cover cell.
    pub is_cover: bool,
}
impl fmt::Debug for ScheduledFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScheduledFrame")
            .field("frame", &"<redacted>")
            .field("payload_len", &self.payload_len)
            .field("sequence", &self.sequence)
            .field("is_cover", &self.is_cover)
            .finish()
    }
}
/// Validated VPN settings and the framing rules that follow from them.
pub struct VpnOverlay {
    config: VpnConfig,
    helper_ticket_issuer_public_key: Option<PublicKey>,
    backend_bootstrap_secret: Option<[u8; 32]>,
}
impl std::fmt::Debug for VpnOverlay {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VpnOverlay")
            .field("config", &"<redacted>")
            .field("helper_ticket_issuer_public_key", &"<pinned>")
            .field("backend_bootstrap_secret", &"<redacted>")
            .finish()
    }
}
impl Drop for VpnOverlay {
    fn drop(&mut self) {
        clear_vpn_overlay_secret(&mut self.backend_bootstrap_secret);
    }
}
fn clear_vpn_overlay_secret(backend_bootstrap_secret: &mut Option<[u8; 32]>) {
    if let Some(secret) = backend_bootstrap_secret {
        zeroize::Zeroize::zeroize(secret);
    }
}
impl VpnOverlay {
    /// Build an overlay from VPN configuration without panicking on malformed fields.
    pub fn try_from_config(mut config: VpnConfig) -> Result<Self, ConfigError> {
        config.validate()?;
        let helper_ticket_issuer_public_key = config.try_helper_ticket_issuer_public_key()?;
        let _ = config.try_backend_endpoint()?;
        let backend_bootstrap_secret = config.try_backend_bootstrap_secret_bytes()?;
        Ok(Self {
            config,
            helper_ticket_issuer_public_key,
            backend_bootstrap_secret,
        })
    }
    /// Build an overlay from validated VPN configuration.
    pub fn from_config(config: VpnConfig) -> Self {
        Self::try_from_config(config).expect("vpn config should validate before overlay creation")
    }
    /// Access the raw VPN configuration.
    pub fn config(&self) -> &VpnConfig {
        &self.config
    }
    /// Return the startup-pinned helper-ticket issuer public key.
    pub fn helper_ticket_issuer_public_key(&self) -> Option<&PublicKey> {
        self.helper_ticket_issuer_public_key.as_ref()
    }
    /// Return the startup-loaded backend bootstrap authentication secret.
    pub fn backend_bootstrap_secret(&self) -> Option<&[u8; 32]> {
        self.backend_bootstrap_secret.as_ref()
    }
    /// Return the session and byte meter labels configured for billing.
    pub fn billing_labels(&self) -> (&str, &str) {
        (
            self.config.billing.session_meter_label.as_str(),
            self.config.billing.byte_meter_label.as_str(),
        )
    }
    /// Parse and validate a padded VPN cell frame using the configured cell length.
    pub fn parse_frame(&self, frame: &[u8]) -> Result<VpnCellV1, VpnCellError> {
        self.parse_frame_view(frame).map(VpnCellV1::from)
    }
    fn parse_frame_view<'a>(&self, frame: &'a [u8]) -> Result<VpnCellViewV1<'a>, VpnCellError> {
        let configured_len = usize::from(self.config.cell_size_bytes);
        if configured_len != VPN_CELL_LEN {
            return Err(VpnCellError::FrameLengthMismatch {
                expected: configured_len,
                actual: frame.len(),
            });
        }
        let cell = VpnCellViewV1::parse(frame, self.config.flow_label_bits)?;
        if cell.header.padding_budget_ms != self.config.padding_budget_ms {
            return Err(VpnCellError::PaddingBudgetMismatch {
                expected: self.config.padding_budget_ms,
                actual: cell.header.padding_budget_ms,
            });
        }
        Ok(cell)
    }
    /// Pad and validate an outbound VPN cell into its fixed frame.
    pub fn pad_cell(&self, mut cell: VpnCellV1) -> Result<PaddedCell, VpnFrameBuildError> {
        self.ensure_cell_size()?;
        cell.header
            .flow_label
            .ensure_width(self.config.flow_label_bits)?;
        self.validate_flags(&cell)?;
        cell.header.padding_budget_ms = self.config.padding_budget_ms;
        let payload_len_usize = cell.payload.len();
        let payload_len = u16::try_from(payload_len_usize).map_err(|_| {
            VpnFrameBuildError::Cell(VpnCellError::PayloadLengthMismatch {
                declared: u16::MAX,
                actual: payload_len_usize,
            })
        })?;
        if payload_len_usize > VpnCellV1::max_payload_len() {
            return Err(VpnFrameBuildError::Cell(VpnCellError::PayloadTooLarge {
                max: VpnCellV1::max_payload_len(),
                actual: payload_len_usize,
            }));
        }
        let padded = cell.into_padded_frame()?;
        Ok(PaddedCell {
            payload_len,
            frame: padded,
        })
    }
    /// Construct a data cell honoring the overlay's flow-label width and padding budget.
    pub fn data_cell(
        &self,
        circuit_id: [u8; 16],
        flow_label: VpnFlowLabelV1,
        sequence: u64,
        ack: u64,
        flags: VpnCellFlagsV1,
        payload: Vec<u8>,
    ) -> Result<VpnCellV1, VpnFrameBuildError> {
        flow_label.ensure_width(self.config.flow_label_bits)?;
        let payload_len = u16::try_from(payload.len()).map_err(|_| {
            VpnFrameBuildError::Cell(VpnCellError::PayloadLengthMismatch {
                declared: u16::MAX,
                actual: payload.len(),
            })
        })?;
        if payload.len() > VpnCellV1::max_payload_len() {
            return Err(VpnFrameBuildError::Cell(VpnCellError::PayloadTooLarge {
                max: VpnCellV1::max_payload_len(),
                actual: payload.len(),
            }));
        }
        let cell = VpnCellV1 {
            header: VpnCellHeaderV1 {
                version: 1,
                class: VpnCellClassV1::Data,
                flags,
                circuit_id,
                flow_label,
                sequence,
                ack,
                padding_budget_ms: self.config.padding_budget_ms,
                payload_len,
            },
            payload,
        };
        self.validate_flags(&cell)?;
        Ok(cell)
    }
    /// Build a cover frame using the configured padding budget and supplied metadata.
    pub fn cover_frame(
        &self,
        meta: &CoverFrameMeta,
        sequence: u64,
    ) -> Result<PaddedCell, VpnFrameBuildError> {
        self.ensure_cell_size()?;
        meta.flow_label.ensure_width(self.config.flow_label_bits)?;
        let mut flags = meta.flags;
        if !flags.is_cover() {
            flags = VpnCellFlagsV1::from_bits(flags.bits() | VpnCellFlagsV1::COVER);
        }
        let cell = VpnCellV1 {
            header: VpnCellHeaderV1 {
                version: 1,
                class: VpnCellClassV1::Cover,
                flags,
                circuit_id: meta.circuit_id,
                flow_label: meta.flow_label,
                sequence,
                ack: meta.ack,
                padding_budget_ms: self.config.padding_budget_ms,
                payload_len: 0,
            },
            payload: Vec::new(),
        };
        self.validate_flags(&cell)?;
        let padded = cell.into_padded_frame()?;
        Ok(PaddedCell {
            frame: padded,
            payload_len: 0,
        })
    }
    /// Start a new VPN session and return a handle for accounting.
    pub fn start_session(&self, metrics: Arc<Metrics>) -> VpnSession {
        metrics.record_vpn_session();
        VpnSession::from_parts(metrics)
    }
    /// Start a new VPN session and return an adapter for recording ingress/egress.
    pub fn start_adapter(&self, metrics: Arc<Metrics>) -> VpnAdapter {
        let session = self.start_session(metrics);
        VpnAdapter::new(session, self.framing_only_overlay())
    }
    /// Start a new VPN session and return a bridge bound to the supplied identifiers.
    ///
    /// # Errors
    ///
    /// Returns [`VpnFrameBuildError::CoverRandomnessUnavailable`] when the operating
    /// system cannot provide a fresh, nonzero cover-scheduling seed.
    pub fn start_bridge(
        &self,
        metrics: Arc<Metrics>,
        circuit_id: [u8; 16],
        flow_label: VpnFlowLabelV1,
    ) -> Result<VpnBridge, VpnFrameBuildError> {
        let adapter = self.start_adapter(metrics);
        VpnBridge::new(adapter, circuit_id, flow_label)
    }
    fn framing_only_overlay(&self) -> Self {
        Self {
            config: self.config.clone(),
            helper_ticket_issuer_public_key: None,
            backend_bootstrap_secret: None,
        }
    }
    fn ensure_cell_size(&self) -> Result<(), VpnFrameBuildError> {
        let configured = usize::from(self.config.cell_size_bytes);
        if configured != VPN_CELL_LEN {
            return Err(VpnFrameBuildError::CellSizeMismatch {
                expected: VPN_CELL_LEN,
                actual: configured,
            });
        }
        Ok(())
    }
    fn validate_flags(&self, cell: &VpnCellV1) -> Result<(), VpnFrameBuildError> {
        if cell.header.flags.has_unknown_bits() {
            return Err(VpnFrameBuildError::Cell(VpnCellError::InvalidFlags {
                bits: cell.header.flags.bits(),
                allowed: VpnCellFlagsV1::ALLOWED_MASK,
            }));
        }
        let is_cover_class = cell.header.class == VpnCellClassV1::Cover;
        if cell.header.flags.is_cover() != is_cover_class {
            return Err(VpnFrameBuildError::Cell(VpnCellError::FlagClassMismatch {
                class: cell.header.class,
                flags: cell.header.flags,
            }));
        }
        Ok(())
    }
}
/// Read and validate a padded VPN cell from the provided reader.
pub async fn read_frame<R: AsyncRead + Unpin>(
    overlay: &VpnOverlay,
    reader: &mut R,
) -> Result<VpnCellV1, VpnFrameIoError> {
    let mut frame = VpnPaddedCellV1::zeroed();
    read_frame_into(overlay, reader, &mut frame)
        .await
        .map(VpnCellV1::from)
}
/// Read and validate a frame in the caller's scrubbed buffer.
pub(crate) async fn read_frame_into<'a, R: AsyncRead + Unpin>(
    overlay: &VpnOverlay,
    reader: &mut R,
    frame: &'a mut VpnPaddedCellV1,
) -> Result<VpnCellViewV1<'a>, VpnFrameIoError> {
    let mut read = 0usize;
    while read < VPN_CELL_LEN {
        let n = reader
            .read(&mut frame.as_mut()[read..])
            .await
            .map_err(VpnFrameIoError::Io)?;
        if n == 0 {
            return Err(VpnFrameIoError::FrameLength {
                expected: VPN_CELL_LEN,
                actual: read,
            });
        }
        read += n;
    }
    overlay
        .parse_frame_view(VpnPaddedCellV1::as_ref(frame))
        .map_err(VpnFrameIoError::from)
}
/// Write a padded VPN cell frame to the provided writer.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    cell: &PaddedCell,
) -> Result<(), VpnFrameIoError> {
    write_frame_bytes(writer, cell.frame.as_ref()).await
}
async fn write_frame_bytes<W: AsyncWrite + Unpin>(
    writer: &mut W,
    bytes: &[u8],
) -> Result<(), VpnFrameIoError> {
    if bytes.len() != VPN_CELL_LEN {
        return Err(VpnFrameIoError::FrameLength {
            expected: VPN_CELL_LEN,
            actual: bytes.len(),
        });
    }
    writer.write_all(bytes).await.map_err(VpnFrameIoError::Io)?;
    // A SoraNet `RecordWriter` intentionally buffers the most recently accepted
    // authenticated record. Flush at the application-cell boundary so a final
    // or one-cell packet cannot wait for an unrelated later write.
    writer.flush().await.map_err(VpnFrameIoError::Io)
}
fn cover_plan_from_config(
    config: &VpnConfig,
    data_frames: usize,
    seed: [u8; 32],
) -> Vec<VpnCoverPlanEntryV1> {
    if !config.cover.enabled {
        return (0..data_frames)
            .map(|_| VpnCoverPlanEntryV1 {
                slot_ms: 0,
                is_cover: false,
            })
            .collect();
    }
    let cover_ratio = config.cover.cover_to_data_per_mille.min(1_000);
    VpnCoverScheduleV1 {
        cover_to_data_per_mille: cover_ratio,
        heartbeat_ms: config.cover.heartbeat_ms,
        max_cover_burst: config
            .cover
            .max_cover_burst
            .min(VPN_MAX_COVER_BURST_CELLS_V1),
        jitter_ms: config.cover.max_jitter_millis,
    }
    .plan_for_data(seed, data_frames)
}
/// Limits the rate of one direction of a circuit and allows short bursts.
///
/// The limit applies to the whole life of the pacer and not to each packet, so small packets do
/// not raise the rate and an idle circuit cannot save up more than one burst.
#[derive(Debug, Clone)]
pub struct VpnPacer {
    units_per_sec: u64,
    burst: Duration,
    /// Time at which everything admitted so far has been sent at the configured rate.
    drained_at: TokioInstant,
}
impl VpnPacer {
    /// Create a pacer that admits `burst` units at once and `units_per_sec` in the long run.
    pub fn new(units_per_sec: u64, burst: u64) -> Self {
        let units_per_sec = units_per_sec.max(1);
        Self {
            units_per_sec,
            burst: Self::duration(units_per_sec, burst),
            drained_at: TokioInstant::now(),
        }
    }
    fn duration(units_per_sec: u64, units: u64) -> Duration {
        let nanos = u128::from(units) * 1_000_000_000 / u128::from(units_per_sec);
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }
    /// Wait until `units` more may be sent.
    pub async fn admit(&mut self, units: u64) {
        let now = TokioInstant::now();
        let drained_at = self.drained_at.max(now) + Self::duration(self.units_per_sec, units);
        match drained_at.checked_sub(self.burst) {
            Some(admitted_at) if admitted_at > now => sleep_until(admitted_at).await,
            // A due cell needs no timer, but a run of due cells must still share the executor.
            _ => tokio::task::coop::consume_budget().await,
        }
        self.drained_at = drained_at;
    }
}
/// Build a schedule that interleaves data frames with cover cells.
///
/// Every cell is assigned one contiguous, direction-wide sequence in transmission
/// order, beginning at [`CoverFrameMeta::start_sequence`]. Incoming data-cell
/// sequence values are intentionally replaced so cover and data traffic cannot
/// create overlapping replay windows.
pub fn schedule_frames(
    overlay: &VpnOverlay,
    data_cells: Vec<VpnCellV1>,
    cover_meta: CoverFrameMeta,
    seed: [u8; 32],
) -> Result<Vec<ScheduledFrame>, VpnFrameBuildError> {
    if seed.iter().all(|byte| *byte == 0) {
        return Err(VpnFrameBuildError::InvalidCoverSeed);
    }
    let plan = cover_plan_from_config(&overlay.config, data_cells.len(), seed);
    let total_frames = plan.len();
    let frame_count =
        u64::try_from(total_frames).map_err(|_| VpnFrameBuildError::SequenceExhausted)?;
    cover_meta
        .start_sequence
        .checked_add(frame_count)
        .ok_or(VpnFrameBuildError::SequenceExhausted)?;
    let mut data_iter = data_cells.into_iter();
    let mut schedule = Vec::with_capacity(total_frames);
    let mut sequence = cover_meta.start_sequence;
    for entry in plan {
        let assigned_sequence = sequence;
        let (prepared, is_cover) = if entry.is_cover {
            (overlay.cover_frame(&cover_meta, sequence)?, true)
        } else if let Some(mut data) = data_iter.next() {
            data.header.sequence = sequence;
            (overlay.pad_cell(data)?, false)
        } else {
            (overlay.cover_frame(&cover_meta, sequence)?, true)
        };
        sequence = sequence
            .checked_add(1)
            .ok_or(VpnFrameBuildError::SequenceExhausted)?;
        schedule.push(ScheduledFrame {
            payload_len: prepared.payload_len,
            frame: prepared.frame,
            sequence: assigned_sequence,
            is_cover,
        });
    }
    Ok(schedule)
}
/// Send the scheduled frames at the rate of `pacer` and account for each delivered frame.
pub async fn send_scheduled_frames<W: AsyncWrite + Unpin>(
    schedule: &[ScheduledFrame],
    writer: &mut W,
    session: &VpnSession,
    pacer: &mut VpnPacer,
) -> Result<(), VpnFrameIoError> {
    for scheduled in schedule {
        pacer.admit(VPN_CELL_LEN as u64).await;
        // Burn the sequence before attempting I/O. Reusing it after an
        // ambiguous partial write would violate the direction-wide replay
        // invariant; accounting is still committed only after a full write.
        session.record_egress_sequence(scheduled.sequence)?;
        write_frame_bytes(writer, scheduled.frame.as_ref()).await?;
        session
            .metrics()
            .record_vpn_frame_egress_count(1, scheduled.is_cover);
        session.record_egress(u64::from(scheduled.payload_len), scheduled.is_cover);
    }
    Ok(())
}
/// Sequence numbers and traffic metrics of one circuit.
#[derive(Debug, Clone)]
pub struct VpnSession {
    metrics: Arc<Metrics>,
    state: Arc<VpnSessionState>,
}
#[derive(Debug)]
struct VpnSessionState {
    last_ingress_sequence: Mutex<Option<u64>>,
    last_egress_sequence: Mutex<Option<u64>>,
    unavailable: AtomicBool,
}
impl VpnSession {
    /// Construct a session without incrementing the session counter. Intended for tests or
    /// adapters that already bumped the session meter elsewhere.
    pub fn from_parts(metrics: Arc<Metrics>) -> Self {
        Self {
            metrics,
            state: Arc::new(VpnSessionState {
                last_ingress_sequence: Mutex::new(None),
                last_egress_sequence: Mutex::new(None),
                unavailable: AtomicBool::new(false),
            }),
        }
    }
    /// Record aggregate byte counts against the session.
    pub fn record_bytes(&self, bytes: u64) {
        self.metrics.record_vpn_bytes(bytes);
    }
    /// Expose the metrics registry backing this session.
    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }
    pub fn record_ingress(&self, bytes: u64, is_cover: bool) {
        self.metrics.record_vpn_ingress(bytes, is_cover);
    }
    pub fn record_egress(&self, bytes: u64, is_cover: bool) {
        self.metrics.record_vpn_egress(bytes, is_cover);
    }
    pub(crate) fn record_classified_ingress(&self, class: VpnCellClassV1, payload_len: u64) {
        match class {
            VpnCellClassV1::Data => {
                self.metrics.record_vpn_frame_ingress(false);
                self.record_ingress(payload_len, false);
            }
            VpnCellClassV1::Cover => {
                self.metrics.record_vpn_frame_ingress(true);
                self.record_ingress(payload_len, true);
            }
            VpnCellClassV1::KeepAlive | VpnCellClassV1::Control => {
                self.metrics.record_vpn_control_ingress(payload_len);
            }
        }
    }
    pub(crate) fn record_classified_egress(&self, class: VpnCellClassV1, payload_len: u64) {
        match class {
            VpnCellClassV1::Data => {
                self.metrics.record_vpn_frame_egress(false);
                self.record_egress(payload_len, false);
            }
            VpnCellClassV1::Cover => {
                self.metrics.record_vpn_frame_egress(true);
                self.record_egress(payload_len, true);
            }
            VpnCellClassV1::KeepAlive | VpnCellClassV1::Control => {
                self.metrics.record_vpn_control_egress(payload_len);
            }
        }
    }
    /// Parse and account for an ingress VPN frame. Returns the parsed cell on success.
    ///
    /// Control/keepalive cells are tracked via control metrics and excluded from receipts.
    pub fn record_frame_ingress(
        &self,
        overlay: &VpnOverlay,
        frame: &[u8],
    ) -> Result<VpnCellV1, VpnSessionStateError> {
        let cell = overlay
            .parse_frame(frame)
            .map_err(VpnSessionStateError::Cell)?;
        self.record_ingress_sequence(cell.header.sequence)?;
        self.record_parsed_ingress(&cell);
        Ok(cell)
    }
    /// Parse and account for an egress VPN frame. Returns the parsed cell on success.
    ///
    /// Control/keepalive cells are tracked via control metrics and excluded from receipts.
    pub fn record_frame_egress(
        &self,
        overlay: &VpnOverlay,
        frame: &[u8],
    ) -> Result<VpnCellV1, VpnSessionStateError> {
        let cell = overlay
            .parse_frame(frame)
            .map_err(VpnSessionStateError::Cell)?;
        self.record_egress_sequence(cell.header.sequence)?;
        self.record_parsed_egress(&cell);
        Ok(cell)
    }
    pub(crate) fn record_ingress_sequence(
        &self,
        sequence: u64,
    ) -> Result<(), VpnSessionStateError> {
        record_monotonic_sequence(
            &self.state.last_ingress_sequence,
            &self.state.unavailable,
            sequence,
        )
    }
    pub(crate) fn record_egress_sequence(&self, sequence: u64) -> Result<(), VpnSessionStateError> {
        record_monotonic_sequence(
            &self.state.last_egress_sequence,
            &self.state.unavailable,
            sequence,
        )
    }
    /// Account for a parsed ingress cell without re-validating the frame.
    pub(crate) fn record_parsed_ingress(&self, cell: &VpnCellV1) {
        self.record_classified_ingress(cell.header.class, cell.payload.len() as u64);
    }
    /// Account for a parsed egress cell without re-validating the frame.
    pub(crate) fn record_parsed_egress(&self, cell: &VpnCellV1) {
        self.record_classified_egress(cell.header.class, cell.payload.len() as u64);
    }
}
fn record_monotonic_sequence(
    last: &Mutex<Option<u64>>,
    unavailable: &AtomicBool,
    sequence: u64,
) -> Result<(), VpnSessionStateError> {
    if unavailable.load(Ordering::Acquire) {
        return Err(VpnSessionStateError::StateUnavailable);
    }
    let mut guard = match last.lock() {
        Ok(guard) => guard,
        Err(_) => {
            unavailable.store(true, Ordering::Release);
            return Err(VpnSessionStateError::StateUnavailable);
        }
    };
    if unavailable.load(Ordering::Acquire) {
        return Err(VpnSessionStateError::StateUnavailable);
    }
    if let Some(previous) = *guard
        && sequence <= previous
    {
        return Err(VpnSessionStateError::Cell(
            VpnCellError::NonMonotonicSequence {
                last: previous,
                actual: sequence,
            },
        ));
    }
    *guard = Some(sequence);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::Metrics;
    use iroha_crypto::{Algorithm, KeyPair};
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        pin::Pin,
        sync::Arc,
        task::{Context, Poll},
        time::Duration,
    };

    struct FlushFailWriter;

    impl AsyncWrite for FlushFailWriter {
        fn poll_write(
            self: Pin<&mut Self>,
            _context: &mut Context<'_>,
            buffer: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Ok(buffer.len()))
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _context: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            Poll::Ready(Err(std::io::Error::other("fixture flush failure")))
        }

        fn poll_shutdown(
            self: Pin<&mut Self>,
            _context: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn poison<T>(mutex: &Mutex<T>) {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let _guard = mutex.lock().expect("unpoisoned fixture mutex");
            panic!("poison security-state fixture mutex");
        }));
        assert!(result.is_err());
    }

    #[test]
    fn poisoned_replay_state_permanently_rejects_the_session() {
        let session = VpnSession::from_parts(Arc::new(Metrics::new()));
        poison(&session.state.last_ingress_sequence);

        assert_eq!(
            session.record_ingress_sequence(1),
            Err(VpnSessionStateError::StateUnavailable)
        );
        session.state.last_ingress_sequence.clear_poison();
        assert_eq!(
            session.record_egress_sequence(1),
            Err(VpnSessionStateError::StateUnavailable),
            "clearing the mutex poison must not reopen the session"
        );
    }

    #[tokio::test]
    async fn scheduled_frame_flush_failure_burns_sequence_without_accounting() {
        let metrics = Arc::new(Metrics::new());
        let session = VpnSession::from_parts(Arc::clone(&metrics));
        let schedule = [ScheduledFrame {
            frame: VpnPaddedCellV1::zeroed(),
            payload_len: 17,
            sequence: 42,
            is_cover: false,
        }];
        let mut pacer = VpnPacer::new(1_000_000, 1_000_000);
        let error = send_scheduled_frames(&schedule, &mut FlushFailWriter, &session, &mut pacer)
            .await
            .expect_err("a failed transport flush must abort the schedule");
        assert!(matches!(error, VpnFrameIoError::Io(_)));
        assert_eq!(
            *session
                .state
                .last_egress_sequence
                .lock()
                .expect("sequence fixture lock"),
            Some(42),
            "an ambiguously written sequence must never be reused"
        );
        let recorded = metrics.snapshot();
        assert_eq!(
            (recorded.vpn_egress_frames, recorded.vpn_egress_bytes),
            (0, 0)
        );
    }

    /// Milliseconds after which each of `count` calls returned.
    async fn admission_times(pacer: &mut VpnPacer, units: u64, count: usize) -> Vec<u128> {
        let start = TokioInstant::now();
        let mut times = Vec::with_capacity(count);
        for _ in 0..count {
            pacer.admit(units).await;
            times.push(start.elapsed().as_millis());
        }
        times
    }

    #[tokio::test(start_paused = true)]
    async fn the_pacer_admits_one_burst_and_then_the_configured_rate() {
        let mut pacer = VpnPacer::new(1_000, 300);
        assert_eq!(
            admission_times(&mut pacer, 100, 6).await,
            [0, 0, 0, 100, 200, 300]
        );
        // An hour of silence saves up one burst and no more.
        tokio::time::sleep(Duration::from_hours(1)).await;
        assert_eq!(
            admission_times(&mut pacer, 100, 5).await,
            [0, 0, 0, 100, 200]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_unit_larger_than_the_burst_still_passes() {
        let mut pacer = VpnPacer::new(1_000, 10);
        assert_eq!(admission_times(&mut pacer, 110, 2).await, [100, 210]);
    }

    #[test]
    fn overlay_debug_redacts_and_drop_clears_backend_secret() {
        let issuer =
            KeyPair::try_from_seed(vec![0xA5; 32], Algorithm::Ed25519).expect("issuer keypair");
        let overlay = VpnOverlay {
            config: VpnConfig::default(),
            helper_ticket_issuer_public_key: Some(issuer.public_key().clone()),
            backend_bootstrap_secret: Some([0x5A; 32]),
        };
        let rendered = format!("{overlay:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("165, 165"));
        assert!(!rendered.contains("90, 90"));
        let framing = overlay.framing_only_overlay();
        assert!(framing.helper_ticket_issuer_public_key().is_none());
        assert!(framing.backend_bootstrap_secret().is_none());

        let mut backend = Some([0x5A; 32]);
        clear_vpn_overlay_secret(&mut backend);
        assert_eq!(backend, Some([0; 32]));
    }
    #[test]
    fn vpn_frame_debug_output_redacts_traffic_identity() {
        let overlay = VpnOverlay::from_config(VpnConfig::default());
        let flow_label = VpnFlowLabelV1::from_u32(1).expect("flow label");
        let padded = overlay
            .pad_cell(
                overlay
                    .data_cell(
                        [0xA5; 16],
                        flow_label,
                        1,
                        0,
                        VpnCellFlagsV1::new(false, false, false, false),
                        vec![0xA5; 4],
                    )
                    .expect("data cell"),
            )
            .expect("padded cell");
        let padded_rendered = format!("{padded:?}");
        let scheduled = ScheduledFrame {
            frame: padded.frame,
            payload_len: padded.payload_len,
            sequence: 1,
            is_cover: false,
        };
        for rendered in [padded_rendered, format!("{scheduled:?}")] {
            assert!(rendered.contains("<redacted>"));
            assert!(!rendered.contains("165, 165"));
        }
    }
    #[test]
    fn cover_plan_allows_full_ratio() {
        let frames = 64usize;
        let mut cfg = VpnConfig::default();
        cfg.cover.enabled = true;
        cfg.cover.cover_to_data_per_mille = 1_000;
        cfg.cover.max_cover_burst = frames as u16;
        cfg.cover.heartbeat_ms = 1;
        cfg.cover.max_jitter_millis = 0;
        let mut capped = cfg.clone();
        capped.cover.cover_to_data_per_mille = 999;
        let mut found = false;
        let mut plan_full = Vec::new();
        let mut plan_capped = Vec::new();
        for byte in 0u8..=255 {
            let seed = [byte; 32];
            plan_full = cover_plan_from_config(&cfg, 1, seed);
            plan_capped = cover_plan_from_config(&capped, 1, seed);
            if plan_full != plan_capped {
                found = true;
                break;
            }
        }
        assert!(
            found,
            "expected to find a seed that distinguishes 1000 from 999"
        );
        assert_eq!(plan_full.len(), frames + 1);
        assert!(plan_full[..frames].iter().all(|entry| entry.is_cover));
        assert!(!plan_full[frames].is_cover);
        assert!(plan_capped.len() < plan_full.len());
        assert!(!plan_capped.last().unwrap().is_cover);
    }
}
