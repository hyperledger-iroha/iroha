//! Runtime streaming handshake state.
//!
//! The handle maintained here keeps per-peer `StreamingSession` records so that incoming
//! control-plane frames (key updates, content-key rotations) can be validated and made
//! available to higher-level components.

use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    error::Error as StdError,
    fmt, fs, io,
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};

use blake3::Hasher as Blake3Hasher;
use data_events::{
    DomainEvent, StreamingPrivacyRelay, StreamingPrivacyRoute, StreamingRouteBinding,
    StreamingSoranetAccessKind, StreamingSoranetRoute, StreamingTicketReady,
    StreamingTicketRevoked,
};
use iroha_config::parameters::{actual, defaults as config_defaults};
use iroha_crypto::{
    PrivateKey, SessionKey,
    encryption::{ChaCha20Poly1305, Error as EncryptionError, SymmetricEncryptor},
    streaming::{
        FeedbackStateSnapshot, HandshakeError, KeyMaterialError, StreamingKeyMaterial,
        StreamingSession, StreamingSessionSnapshot,
    },
};
use iroha_data_model::{
    domain::DomainId,
    events::{
        EventBox,
        data::{DataEvent, prelude as data_events, prelude::StreamingSoranetStreamTag},
    },
    peer::{Peer, PeerId},
    soranet::ticket::TicketCommitmentError,
};
#[cfg(test)]
use iroha_data_model::{
    metadata::Metadata,
    soranet::ticket::{TicketBodyV1, TicketEnvelopeV1, TicketScopeV1},
};
use iroha_logger::warn;
#[cfg(feature = "quic")]
use iroha_p2p::streaming::{CapabilityNegotiation, StreamingConnection};
use iroha_p2p::{Post, Priority};
#[cfg(feature = "quic")]
use norito::streaming::{CapabilityAck, CapabilityReport, TransportCapabilities};
use norito::{
    Error as NoritoError, NoritoDeserialize, NoritoSerialize,
    core::{self as norito_core},
    streaming::{
        BUNDLED_RANS_BUILD_AVAILABLE, BUNDLED_RANS_GPU_BUILD_AVAILABLE, BundleAnsTables,
        BundleTableError, CapabilityFlags, CapabilityRole, ContentKeyUpdate, ControlFrame,
        EncryptionSuite, EntropyMode, FeedbackHintFrame, Hash, KeyUpdate, ManifestAnnounceFrame,
        ManifestV1, PrivacyCapabilities, PrivacyRelay, PrivacyRoute, PrivacyRouteUpdate,
        ReceiverReport, SoranetAccessKind, SoranetStreamTag, SyncDiagnostics,
        TransportCapabilityResolution, crypto::TransportKeys, default_bundle_tables,
        load_bundle_tables_from_toml,
    },
    to_bytes,
};
use thiserror::Error;
use tokio::sync::broadcast;

#[cfg(feature = "telemetry")]
use crate::telemetry::StreamingTelemetry;
use crate::{IrohaNetwork, NetworkMessage};

#[derive(Debug)]
struct StreamingState {
    viewer_sessions: RwLock<BTreeMap<PeerId, StreamingSession>>,
    publisher_sessions: RwLock<BTreeMap<PeerId, StreamingSession>>,
    stream_tickets: RwLock<BTreeMap<Hash, StreamTicketState>>,
    route_index: RwLock<BTreeMap<Hash, Hash>>,
    ticket_nullifiers: RwLock<BTreeMap<Hash, Hash>>,
}

impl StreamingState {
    fn new() -> Self {
        Self {
            viewer_sessions: RwLock::new(BTreeMap::new()),
            publisher_sessions: RwLock::new(BTreeMap::new()),
            stream_tickets: RwLock::new(BTreeMap::new()),
            route_index: RwLock::new(BTreeMap::new()),
            ticket_nullifiers: RwLock::new(BTreeMap::new()),
        }
    }
}

#[inline]
fn stream_hash_from_crypto(hash: &iroha_crypto::Hash) -> Hash {
    (*hash).into()
}

fn global_handle_storage() -> &'static RwLock<Option<StreamingHandle>> {
    static GLOBAL_HANDLE: OnceLock<RwLock<Option<StreamingHandle>>> = OnceLock::new();
    GLOBAL_HANDLE.get_or_init(|| RwLock::new(None))
}

/// Register the process-wide streaming handle so other subsystems (e.g. overlays)
/// can reference negotiated transport metadata when needed.
pub fn set_global_handle(handle: StreamingHandle) {
    let mut guard = global_handle_storage()
        .write()
        .expect("global streaming handle lock poisoned");
    *guard = Some(handle);
}

/// Clear the process-wide streaming handle. Mainly used by tests to avoid
/// leaking state between scenarios.
pub fn clear_global_handle() {
    let mut guard = global_handle_storage()
        .write()
        .expect("global streaming handle lock poisoned");
    *guard = None;
}

/// Retrieve the registered streaming handle (if any).
#[must_use]
pub fn global_handle() -> Option<StreamingHandle> {
    global_handle_storage()
        .read()
        .expect("global streaming handle lock poisoned")
        .clone()
}

#[derive(Clone, Debug)]
pub(crate) struct SoranetRouteDefaults {
    enabled: bool,
    channel_salt: String,
    exit_multiaddr: String,
    padding_budget_ms: Option<u16>,
    access_kind: SoranetAccessKind,
    stream_tag: SoranetStreamTag,
}

impl SoranetRouteDefaults {
    fn populate(&self, stream_id: &Hash, route: &mut StreamingPrivacyRoute) {
        if !self.enabled || route.soranet().is_some() {
            return;
        }

        let channel_id = self.derive_channel_id(stream_id, &route.route_id);
        let soranet_route = StreamingSoranetRoute::new(
            channel_id,
            self.exit_multiaddr.clone(),
            self.padding_budget_ms,
            StreamingSoranetAccessKind::from(self.access_kind),
            StreamingSoranetStreamTag::from(self.stream_tag),
        );
        route.set_soranet(Some(soranet_route));
    }

    fn derive_channel_id(&self, stream_id: &Hash, route_id: &[u8; 32]) -> [u8; 32] {
        let mut hasher = Blake3Hasher::new();
        hasher.update(self.channel_salt.as_bytes());
        hasher.update(stream_id);
        hasher.update(route_id);
        hasher.finalize().into()
    }
}

impl From<&actual::StreamingSoranet> for SoranetRouteDefaults {
    fn from(config: &actual::StreamingSoranet) -> Self {
        let access_kind = match config.access_kind {
            actual::StreamingSoranetAccessKind::ReadOnly => SoranetAccessKind::ReadOnly,
            actual::StreamingSoranetAccessKind::Authenticated => SoranetAccessKind::Authenticated,
        };

        Self {
            enabled: config.enabled,
            channel_salt: config.channel_salt.clone(),
            exit_multiaddr: config.exit_multiaddr.clone(),
            padding_budget_ms: config.padding_budget_ms,
            access_kind,
            stream_tag: SoranetStreamTag::NoritoStream,
        }
    }
}

#[derive(Clone, Debug)]
struct RouteProvisionState {
    route: StreamingPrivacyRoute,
    last_provisioned_segment: Option<u64>,
    acked: bool,
}

#[derive(Clone, Debug)]
struct StreamTicketState {
    domain: DomainId,
    ticket: data_events::StreamingTicketRecord,
    routes: BTreeMap<Hash, RouteProvisionState>,
    order: Vec<Hash>,
}

/// Prepared privacy-route update coupled with the corresponding exit relay metadata.
#[derive(Clone, Debug)]
pub struct PreparedPrivacyRouteUpdate {
    /// Exit relay that must receive the update.
    pub exit_relay: PrivacyRelay,
    /// Payload delivered over the control plane.
    pub update: PrivacyRouteUpdate,
}

#[derive(Clone, Debug)]
struct PendingPrivacyRouteUpdate {
    prepared: PreparedPrivacyRouteUpdate,
    expiry: u64,
}

/// Error surfaced by the `SoraNet` circuit transport when registering privacy routes.
#[derive(Debug)]
pub struct SoranetTransportError {
    message: String,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl SoranetTransportError {
    /// Construct a transport error with the provided message.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            source: None,
        }
    }

    /// Attach an underlying source error to the transport error.
    #[must_use]
    pub fn with_source(
        message: impl Into<String>,
        source: impl StdError + Send + Sync + 'static,
    ) -> Self {
        Self {
            message: message.into(),
            source: Some(Box::new(source)),
        }
    }
}

impl fmt::Display for SoranetTransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl StdError for SoranetTransportError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source
            .as_ref()
            .map(|boxed| -> &(dyn StdError + 'static) { boxed.as_ref() })
    }
}

/// Abstraction over the `SoraNet` circuit transport that receives blinded route metadata.
pub trait SoranetRouteProvisionTx: Send + Sync + 'static {
    /// Submit a privacy route update to the `SoraNet` circuit manager before the exit acknowledges
    /// provisioning.
    ///
    /// # Errors
    /// Returns an error when the transport refuses or fails to stage the route update.
    fn provision_privacy_route(
        &self,
        update: &PrivacyRouteUpdate,
        exit: &PrivacyRelay,
    ) -> Result<(), SoranetTransportError>;
}

#[derive(Clone)]
struct SoranetProvisionJob {
    transport: Arc<dyn SoranetRouteProvisionTx>,
    update: PrivacyRouteUpdate,
    exit_relay: PrivacyRelay,
    expiry: u64,
}

#[derive(Debug)]
struct SoranetProvisionQueue {
    sender: mpsc::SyncSender<SoranetProvisionJob>,
}

impl SoranetProvisionQueue {
    #[cfg(feature = "telemetry")]
    fn new(
        state: Arc<StreamingState>,
        capacity: usize,
        telemetry: Option<StreamingTelemetry>,
    ) -> Self {
        let capacity = capacity.max(1);
        let (sender, receiver) = mpsc::sync_channel(capacity);
        thread::Builder::new()
            .name("soranet-provisioner".to_string())
            .spawn(move || soranet_provision_worker(state, receiver, telemetry))
            .expect("soranet provision worker must spawn");
        Self { sender }
    }

    #[cfg(not(feature = "telemetry"))]
    fn new(state: Arc<StreamingState>, capacity: usize) -> Self {
        let capacity = capacity.max(1);
        let (sender, receiver) = mpsc::sync_channel(capacity);
        thread::Builder::new()
            .name("soranet-provisioner".to_string())
            .spawn(move || soranet_provision_worker(state, receiver))
            .expect("soranet provision worker must spawn");
        Self { sender }
    }

    #[allow(clippy::result_large_err)]
    fn enqueue(
        &self,
        job: SoranetProvisionJob,
    ) -> Result<(), mpsc::TrySendError<SoranetProvisionJob>> {
        self.sender.try_send(job)
    }
}

/// Filesystem-backed transport that spools privacy-route updates for `SoraNet` exits.
#[derive(Debug)]
pub struct FilesystemSoranetProvisioner {
    spool_dir: PathBuf,
    counter: AtomicU64,
    max_spool_bytes: u64,
    #[cfg(feature = "telemetry")]
    telemetry: Option<StreamingTelemetry>,
}

impl FilesystemSoranetProvisioner {
    /// Construct a new filesystem provisioner rooted at the provided directory.
    #[must_use]
    pub fn new(spool_dir: PathBuf, max_spool_bytes: u64) -> Self {
        Self {
            spool_dir,
            counter: AtomicU64::new(0),
            max_spool_bytes,
            #[cfg(feature = "telemetry")]
            telemetry: None,
        }
    }

    /// Attach a telemetry sink for budget reporting.
    #[cfg(feature = "telemetry")]
    #[must_use]
    pub fn with_telemetry(mut self, telemetry: StreamingTelemetry) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    fn exit_directory(&self, exit: &PrivacyRelay) -> PathBuf {
        let relay_hex = hex::encode(exit.relay_id);
        self.spool_dir.join(format!("exit-{relay_hex}"))
    }

    fn exit_directory_for_update(
        &self,
        exit: &PrivacyRelay,
        update: &PrivacyRouteUpdate,
    ) -> PathBuf {
        let base = self.exit_directory(exit);
        let Some(route) = update.soranet.as_ref() else {
            return base;
        };
        match route.stream_tag {
            SoranetStreamTag::NoritoStream => base.join(NORITO_STREAM_SUBDIR),
            SoranetStreamTag::Kaigi => base.join(KAIGI_STREAM_SUBDIR),
        }
    }

    fn file_names(&self, update: &PrivacyRouteUpdate) -> (String, String) {
        let counter = self.counter.fetch_add(1, Ordering::Relaxed);
        let route_hex = hex::encode(update.route_id);
        let stream_hex = hex::encode(update.stream_id);
        let file = format!("{counter:016x}-route-{route_hex}-stream-{stream_hex}.norito");
        let tmp = Path::new(&file)
            .with_added_extension("tmp")
            .into_os_string()
            .into_string()
            .expect("spool path is valid UTF-8");
        (file, tmp)
    }

    fn spool_usage_bytes(&self) -> Result<u64, SoranetTransportError> {
        if !self.spool_dir.exists() {
            return Ok(0);
        }
        dir_size(&self.spool_dir).map_err(|error| {
            SoranetTransportError::with_source(
                format!(
                    "failed to measure SoraNet spool directory {}",
                    self.spool_dir.display()
                ),
                error,
            )
        })
    }
}

impl SoranetRouteProvisionTx for FilesystemSoranetProvisioner {
    fn provision_privacy_route(
        &self,
        update: &PrivacyRouteUpdate,
        exit: &PrivacyRelay,
    ) -> Result<(), SoranetTransportError> {
        let exit_dir = self.exit_directory_for_update(exit, update);
        fs::create_dir_all(&exit_dir).map_err(|error| {
            SoranetTransportError::with_source(
                format!(
                    "failed to initialise SoraNet spool directory {}",
                    exit_dir.display()
                ),
                error,
            )
        })?;

        let (file_name, tmp_name) = self.file_names(update);
        let final_path = exit_dir.join(file_name);
        let tmp_path = exit_dir.join(tmp_name);

        let bytes = to_bytes(update).map_err(|error| {
            SoranetTransportError::with_source("failed to encode privacy route update", error)
        })?;

        if self.max_spool_bytes > 0 {
            let used = self.spool_usage_bytes()?;
            #[cfg(feature = "telemetry")]
            if let Some(telemetry) = &self.telemetry {
                telemetry.record_storage_budget_usage("soranet_spool", used, self.max_spool_bytes);
            }
            let required = used.saturating_add(bytes.len() as u64);
            if required > self.max_spool_bytes {
                iroha_logger::warn!(
                    used,
                    required,
                    limit = self.max_spool_bytes,
                    path = %self.spool_dir.display(),
                    "SoraNet spool budget exceeded"
                );
                #[cfg(feature = "telemetry")]
                if let Some(telemetry) = &self.telemetry {
                    telemetry.inc_storage_budget_exceeded("soranet_spool");
                }
                return Err(SoranetTransportError::new(format!(
                    "SoraNet spool budget exceeded: used {used} bytes, update {update_len} bytes, limit {limit} bytes",
                    update_len = bytes.len(),
                    limit = self.max_spool_bytes
                )));
            }
        }

        {
            let mut file = fs::File::create(&tmp_path).map_err(|error| {
                SoranetTransportError::with_source(
                    format!("failed to create SoraNet spool file {}", tmp_path.display()),
                    error,
                )
            })?;
            file.write_all(&bytes).map_err(|error| {
                SoranetTransportError::with_source(
                    format!("failed to write SoraNet spool file {}", tmp_path.display()),
                    error,
                )
            })?;
            file.sync_all().map_err(|error| {
                SoranetTransportError::with_source(
                    format!("failed to sync SoraNet spool file {}", tmp_path.display()),
                    error,
                )
            })?;
        }

        fs::rename(&tmp_path, &final_path).map_err(|error| {
            SoranetTransportError::with_source(
                format!(
                    "failed to finalise SoraNet spool file rename to {}",
                    final_path.display()
                ),
                error,
            )
        })?;

        iroha_logger::trace!(
            ?final_path,
            "Queued streaming privacy route update for SoraNet exit relay"
        );
        Ok(())
    }
}

fn mark_privacy_route_provisioned_in_state(
    state: &StreamingState,
    stream_id: &Hash,
    route_id: &Hash,
    expiry: u64,
) -> Result<(), StreamingProcessError> {
    let mut tickets = state
        .stream_tickets
        .write()
        .map_err(|_| StreamingProcessError::StatePoisoned)?;
    let state = tickets
        .get_mut(stream_id)
        .ok_or(StreamingProcessError::MissingStreamTicket { stream: *stream_id })?;
    let route_state =
        state
            .routes
            .get_mut(route_id)
            .ok_or(StreamingProcessError::UnknownPrivacyRoute {
                route_id: *route_id,
            })?;
    route_state.last_provisioned_segment = Some(expiry);
    route_state.acked = false;
    Ok(())
}

fn handle_provisioned_state_update(
    result: Result<(), StreamingProcessError>,
    stream_id: Hash,
    route_id: Hash,
) -> Result<(), StreamingProcessError> {
    match result {
        Ok(()) => Ok(()),
        Err(
            StreamingProcessError::MissingStreamTicket { .. }
            | StreamingProcessError::UnknownPrivacyRoute { .. },
        ) => {
            warn!(
                ?stream_id,
                ?route_id,
                "privacy route state removed during provisioning; skipping update"
            );
            Ok(())
        }
        Err(err) => Err(err),
    }
}

#[cfg(feature = "telemetry")]
#[allow(clippy::needless_pass_by_value)]
fn soranet_provision_worker(
    state: Arc<StreamingState>,
    receiver: mpsc::Receiver<SoranetProvisionJob>,
    telemetry: Option<StreamingTelemetry>,
) {
    while let Ok(job) = receiver.recv() {
        if job.update.soranet.is_some() {
            if let Err(err) = job
                .transport
                .provision_privacy_route(&job.update, &job.exit_relay)
            {
                warn!(
                    route_id = ?job.update.route_id,
                    ?err,
                    "failed to provision SoraNet privacy route update"
                );
                if let Some(telemetry) = &telemetry {
                    telemetry.inc_soranet_provision_failure();
                }
                continue;
            }
        }
        if let Err(err) = handle_provisioned_state_update(
            mark_privacy_route_provisioned_in_state(
                state.as_ref(),
                &job.update.stream_id,
                &job.update.route_id,
                job.expiry,
            ),
            job.update.stream_id,
            job.update.route_id,
        ) {
            warn!(
                route_id = ?job.update.route_id,
                ?err,
                "failed to update privacy route provisioning state"
            );
        }
    }
}

#[cfg(not(feature = "telemetry"))]
#[allow(clippy::needless_pass_by_value)]
fn soranet_provision_worker(
    state: Arc<StreamingState>,
    receiver: mpsc::Receiver<SoranetProvisionJob>,
) {
    while let Ok(job) = receiver.recv() {
        if job.update.soranet.is_some() {
            if let Err(err) = job
                .transport
                .provision_privacy_route(&job.update, &job.exit_relay)
            {
                warn!(
                    route_id = ?job.update.route_id,
                    ?err,
                    "failed to provision SoraNet privacy route update"
                );
                continue;
            }
        }
        if let Err(err) = handle_provisioned_state_update(
            mark_privacy_route_provisioned_in_state(
                state.as_ref(),
                &job.update.stream_id,
                &job.update.route_id,
                job.expiry,
            ),
            job.update.stream_id,
            job.update.route_id,
        ) {
            warn!(
                route_id = ?job.update.route_id,
                ?err,
                "failed to update privacy route provisioning state"
            );
        }
    }
}

fn dir_size(path: &Path) -> io::Result<u64> {
    if !path.exists() {
        return Ok(0);
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            let entry_path = entry.path();
            if file_type.is_dir() {
                stack.push(entry_path);
            } else if file_type.is_file() {
                total = total.saturating_add(entry.metadata()?.len());
            }
        }
    }
    Ok(total)
}

const NORITO_STREAM_SUBDIR: &str = "norito-stream";
const KAIGI_STREAM_SUBDIR: &str = "kaigi-stream";

const SNAPSHOT_VERSION: u8 = 1;
const SNAPSHOT_AAD: &[u8] = b"iroha.streaming.snapshot.v1";

#[cfg(feature = "quic")]
const FEATURE_PRIVACY_REQUIRED: u32 = 1 << 10;
const BUNDLE_ACCEL_CPU_SIMD_BIT: u32 = 1 << 13;
const BUNDLE_ACCEL_GPU_BIT: u32 = 1 << 14;
const BUNDLE_ACCEL_CAPABILITY_MASK: u32 = BUNDLE_ACCEL_CPU_SIMD_BIT | BUNDLE_ACCEL_GPU_BIT;
#[cfg(feature = "quic")]
const FEATURE_PRIVACY_PROVIDER: u32 = 1 << 11;

/// Persisted snapshot entry for a streaming session keyed by peer and role.
#[derive(Clone, Debug, NoritoSerialize, NoritoDeserialize, PartialEq, Eq)]
pub struct StreamingSnapshotEntry {
    /// Role associated with the stored session.
    pub role: CapabilityRole,
    /// Peer identifier owning the session state.
    pub peer: PeerId,
    /// Snapshot exported from [`StreamingSession::snapshot_state`].
    pub snapshot: StreamingSessionSnapshot,
}

#[derive(Debug, NoritoSerialize, NoritoDeserialize, PartialEq, Eq)]
struct StreamingSnapshotFile {
    version: u8,
    entries: Vec<StreamingSnapshotEntry>,
}

enum AlignedSlice<'a> {
    Borrowed(&'a [u8]),
    Owned(OwnedAligned),
}

impl AlignedSlice<'_> {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Borrowed(bytes) => bytes,
            Self::Owned(buffer) => buffer.as_slice(),
        }
    }
}

struct OwnedAligned {
    storage: Vec<u8>,
    start: usize,
    len: usize,
}

impl OwnedAligned {
    fn new(
        bytes: &[u8],
        align: usize,
        payload_offset: usize,
    ) -> Result<Self, StreamingSnapshotError> {
        let buf_len = bytes
            .len()
            .checked_add(align)
            .ok_or(StreamingSnapshotError::Codec(NoritoError::LengthMismatch))?;
        let mut storage = vec![0u8; buf_len];
        let base = storage.as_ptr() as usize;
        let payload_ptr = base + payload_offset;
        let misalign = payload_ptr % align;
        let offset = if misalign == 0 { 0 } else { align - misalign };
        let start = offset;
        let end = start
            .checked_add(bytes.len())
            .ok_or(StreamingSnapshotError::Codec(NoritoError::LengthMismatch))?;
        if end > storage.len() {
            return Err(StreamingSnapshotError::Codec(NoritoError::LengthMismatch));
        }
        storage[start..end].copy_from_slice(bytes);
        Ok(Self {
            storage,
            start,
            len: bytes.len(),
        })
    }

    fn as_slice(&self) -> &[u8] {
        &self.storage[self.start..self.start + self.len]
    }
}

fn align_slice(
    bytes: &[u8],
    align: usize,
    payload_offset: usize,
) -> Result<AlignedSlice<'_>, StreamingSnapshotError> {
    if align <= 1 || (bytes.as_ptr() as usize + payload_offset).is_multiple_of(align) {
        Ok(AlignedSlice::Borrowed(bytes))
    } else {
        OwnedAligned::new(bytes, align, payload_offset).map(AlignedSlice::Owned)
    }
}

/// Derive the symmetric session key used to encrypt streaming snapshots.
#[must_use]
pub fn snapshot_session_key(material: &StreamingKeyMaterial) -> SessionKey {
    material.snapshot_session_key()
}

/// Errors emitted while handling streaming control frames.
#[derive(Debug, Error)]
pub enum StreamingProcessError {
    /// Underlying handshake failure.
    #[error(transparent)]
    Handshake(#[from] HandshakeError),
    /// Negotiated transport capabilities were not recorded for the peer.
    #[error("transport capabilities not negotiated for peer {peer}")]
    MissingTransportCapabilities {
        /// Peer whose negotiated capabilities were missing from state.
        peer: PeerId,
    },
    /// Feedback parity was requested before any feedback frames were processed for the peer.
    #[error("feedback parity not recorded for peer {peer}")]
    MissingFeedbackParity {
        /// Peer whose feedback state has not been established.
        peer: PeerId,
    },
    /// Manifest advertised a hash that does not match the negotiated capabilities.
    #[error(
        "transport capabilities hash mismatch for peer {peer} (expected {expected:?}, found {found:?})"
    )]
    TransportCapabilitiesHashMismatch {
        /// Peer whose manifest failed verification.
        peer: PeerId,
        /// Hash recorded during capability negotiation.
        expected: Hash,
        /// Hash stored in the manifest.
        found: Hash,
    },
    /// Viewer requested feature bits that this node does not support.
    #[error(
        "streaming feature mismatch (requested={requested_bits:#010x}, supported={supported_bits:#010x})"
    )]
    UnsupportedFeatures {
        /// Raw feature bits requested by the peer.
        requested_bits: u32,
        /// Feature bits exposed locally.
        supported_bits: u32,
    },
    /// Peer advertised an invalid streaming protocol version.
    #[error("invalid streaming protocol version {found}")]
    InvalidProtocolVersion {
        /// Protocol version received from the peer.
        found: u16,
    },
    /// Peer advertised a capability report for the wrong endpoint role.
    #[error("invalid capability report role (expected {expected:?}, found {found:?})")]
    InvalidCapabilityReportRole {
        /// Endpoint role required for the frame.
        expected: CapabilityRole,
        /// Endpoint role received from the peer.
        found: CapabilityRole,
    },
    /// Viewer requires privacy overlay while the publisher cannot provide it.
    #[error(
        "viewer requires privacy overlay but publisher capabilities do not advertise a provider"
    )]
    PrivacyOverlayUnsupported,
    /// Viewer does not advertise bundled rANS even though it is required by the publisher.
    #[error("viewer does not advertise bundled rANS support required by the publisher")]
    BundledEntropyUnsupported,
    /// Viewer does not advertise the configured bundled acceleration backend.
    #[error(
        "viewer does not advertise bundled acceleration {required:?} required by the publisher"
    )]
    BundledAccelerationUnsupported {
        /// Acceleration backend configured locally.
        required: actual::BundleAcceleration,
    },
    /// Publisher attempted to emit a bundled manifest without bundled encoder support.
    #[error(
        "manifest entropy mode {manifest:?} is not supported under node configuration {configured:?}"
    )]
    ManifestEntropyModeUnsupported {
        /// Local encoder configuration.
        configured: EntropyMode,
        /// Manifest entropy mode being emitted.
        manifest: EntropyMode,
    },
    /// Bundled manifest advertised a checksum that does not match the configured tables.
    #[error("manifest entropy tables checksum mismatch (expected {expected:?}, found {found:?})")]
    ManifestEntropyTablesMismatch {
        /// Hash of the local bundle tables.
        expected: Hash,
        /// Hash advertised in the manifest (or `None` when not provided).
        found: Option<Hash>,
    },
    /// Viewer received a bundled manifest without negotiating the bundled feature bit.
    #[error(
        "manifest entropy mode {manifest:?} requires FEATURE_ENTROPY_BUNDLED but peer {peer} negotiated bits {negotiated_bits:#010x}"
    )]
    ManifestEntropyModeNotNegotiated {
        /// Peer whose negotiated feature bits were missing the bundled flag.
        peer: PeerId,
        /// Manifest entropy mode being validated.
        manifest: EntropyMode,
        /// Negotiated capability bits recorded for the session.
        negotiated_bits: u32,
    },
    /// Bundled manifest required an acceleration backend that was not negotiated.
    #[error(
        "peer {peer} did not negotiate bundled acceleration {required:?} (bits {negotiated_bits:#010x})"
    )]
    ManifestAccelerationNotNegotiated {
        /// Peer whose negotiated features were missing the acceleration bit.
        peer: PeerId,
        /// Local acceleration requirement.
        required: actual::BundleAcceleration,
        /// Negotiated capability bits recorded for the session.
        negotiated_bits: u32,
    },
    /// Streaming capability ticket has not been registered for the stream.
    #[error("stream {stream:?} has no registered capability ticket")]
    MissingStreamTicket {
        /// Stream identifier.
        stream: Hash,
    },
    /// Privacy route identifier not known to the streaming state.
    #[error("privacy route {route_id:?} is not registered")]
    UnknownPrivacyRoute {
        /// Route identifier.
        route_id: Hash,
    },
    /// Privacy route has not been acknowledged by the exit relay yet.
    #[error("privacy route {route_id:?} has not been acknowledged by the exit relay")]
    PrivacyRouteUnacknowledged {
        /// Route identifier.
        route_id: Hash,
    },
    /// No active privacy routes available when preparing a manifest.
    #[error("stream {stream:?} has no active privacy routes for segment {segment}")]
    NoActivePrivacyRoutes {
        /// Stream identifier.
        stream: Hash,
        /// Segment number being prepared.
        segment: u64,
    },
    /// Access policy ticket mismatch while stamping or validating the manifest.
    #[error(
        "manifest ticket mismatch for stream {stream:?} (expected {expected:?}, found {found:?})"
    )]
    TicketMismatch {
        /// Stream identifier.
        stream: Hash,
        /// Ticket expected by streaming state.
        expected: Hash,
        /// Ticket advertised in the manifest.
        found: Option<Hash>,
    },
    /// Privacy route identifier reused across streams.
    #[error("privacy route {route_id:?} already registered for stream {stream:?}")]
    DuplicatePrivacyRoute {
        /// Route identifier.
        route_id: Hash,
        /// Stream identifier currently owning the route.
        stream: Hash,
    },
    /// Ticket nullifier reused across streams.
    #[error("ticket nullifier {nullifier:?} already registered for stream {stream:?}")]
    DuplicateTicketNullifier {
        /// Ticket nullifier value.
        nullifier: Hash,
        /// Stream identifier currently owning the nullifier.
        stream: Hash,
    },
    /// Ticket envelope attached to a privacy route failed verification.
    #[error("ticket envelope for privacy route {route_id:?} failed verification")]
    TicketEnvelopeInvalid {
        /// Route identifier associated with the invalid envelope.
        route_id: Hash,
        /// Underlying commitment verification error.
        #[source]
        source: TicketCommitmentError,
    },
    /// Ticket nullifier mismatch while processing a revocation.
    #[error(
        "ticket nullifier mismatch for stream {stream:?} (expected {expected:?}, found {found:?})"
    )]
    TicketNullifierMismatch {
        /// Stream identifier.
        stream: Hash,
        /// Nullifier expected by streaming state.
        expected: Hash,
        /// Nullifier advertised in the payload.
        found: Hash,
    },
    /// Privacy routes advertised in the manifest do not match the registered ticket state.
    #[error("manifest privacy routes mismatch for stream {stream:?}")]
    ManifestPrivacyRoutesMismatch {
        /// Stream identifier.
        stream: Hash,
    },
    /// Privacy route expired before the requested provisioning window.
    #[error(
        "privacy route {route_id:?} expired at segment {expiry_segment}, requested window starting at {requested_segment}"
    )]
    PrivacyRouteExpired {
        /// Route identifier.
        route_id: Hash,
        /// Last segment the route is valid for.
        expiry_segment: u64,
        /// First segment requested for provisioning.
        requested_segment: u64,
    },
    /// `SoraNet` transport refused the blinded route provisioning request.
    #[error("failed to provision SoraNet route {route_id:?}: {source}")]
    SoranetProvision {
        /// Route identifier corresponding to the failed provisioning.
        route_id: Hash,
        /// Underlying transport error.
        #[source]
        source: SoranetTransportError,
    },
    /// Transport-level negotiation failure.
    #[cfg(feature = "quic")]
    #[error("streaming transport negotiation failed: {0}")]
    Transport(#[from] iroha_p2p::streaming::quic::Error),
    /// Internal state lock was poisoned.
    #[error("streaming session state poisoned")]
    StatePoisoned,
    /// Viewer telemetry reported sustained audio/video drift beyond the configured thresholds.
    #[error("audio/video sync violation for peer {peer}: {reason}")]
    AudioSyncViolation {
        /// Peer identifier associated with the violation.
        peer: PeerId,
        /// Drift classification that triggered the rejection.
        reason: SyncViolation,
    },
    /// Streaming key material was missing or invalid.
    #[error(transparent)]
    KeyMaterial(#[from] KeyMaterialError),
    /// No key material configured for this handle.
    #[error("streaming key material not configured")]
    MissingKeyMaterial,
}

/// Classification of audio/video sync violations.
#[derive(Clone, Copy, Debug)]
pub enum SyncViolation {
    /// A single sample exceeded the configured hard cap.
    HardCap {
        /// Observed drift in milliseconds.
        observed_ms: u16,
        /// Configured hard cap in milliseconds.
        hard_cap_ms: u16,
        /// Diagnostic window length in milliseconds.
        window_ms: u16,
    },
    /// The EWMA drift exceeded the sustained threshold.
    Ewma {
        /// EWMA drift magnitude (milliseconds).
        ewma_ms: u16,
        /// Configured threshold (milliseconds).
        threshold_ms: u16,
        /// Diagnostic window length in milliseconds.
        window_ms: u16,
    },
}

impl fmt::Display for SyncViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HardCap {
                observed_ms,
                hard_cap_ms,
                window_ms,
            } => write!(
                f,
                "max drift {observed_ms} ms (> {hard_cap_ms} ms cap) within {window_ms} ms window"
            ),
            Self::Ewma {
                ewma_ms,
                threshold_ms,
                window_ms,
            } => write!(
                f,
                "EWMA drift {ewma_ms} ms (> {threshold_ms} ms threshold) within {window_ms} ms window"
            ),
        }
    }
}

/// Errors surfaced while loading or persisting streaming session snapshots.
#[derive(Debug, Error)]
pub enum StreamingSnapshotError {
    /// File-system level persistence failure.
    #[error("streaming snapshot IO error: {0}")]
    Io(#[from] io::Error),
    /// Norito codec failure while encoding or decoding the snapshot set.
    #[error("streaming snapshot codec error: {0}")]
    Codec(#[from] NoritoError),
    /// Encryption or decryption failure while handling snapshot payload.
    #[error("streaming snapshot encryption error: {0}")]
    Encryption(#[from] EncryptionError),
    /// Attempted to persist or load snapshots without configuring an encryption key.
    #[error("streaming snapshot encryption key not configured")]
    MissingEncryptionKey,
    /// Snapshot payload advertised an unsupported version.
    #[error("unsupported streaming snapshot version {found}")]
    UnsupportedVersion {
        /// Version value encountered on disk.
        found: u8,
    },
    /// Session restoration failed due to handshake invariants.
    #[error(transparent)]
    Process(#[from] StreamingProcessError),
}

/// Errors surfaced while applying codec-related configuration.
#[derive(Debug, Error)]
pub enum StreamingCodecConfigError {
    /// Loading or parsing the `SignedRansTablesV1` artefact failed.
    #[error("failed to load bundled rANS tables from `{path}`: {source}")]
    BundleTables {
        /// Path that failed to load.
        path: PathBuf,
        /// Detailed loader error.
        #[source]
        source: BundleTableError,
    },
    /// Configured bundle width exceeds what the artefact provides.
    #[error("configured bundle width {requested} exceeds the available table width {available}")]
    BundleWidth {
        /// Requested width from configuration.
        requested: u8,
        /// Maximum width supported by the artefact.
        available: u8,
    },
    /// Configured a GPU bundle-acceleration backend without compiling GPU support.
    #[error(
        "bundle acceleration {requested:?} requires a GPU-enabled bundled build \
         (ENABLE_RANS_BUNDLES=1 plus `codec-gpu-metal`/`codec-gpu-cuda`)"
    )]
    BundleAccelerationUnavailable {
        /// Acceleration backend requested by configuration.
        requested: actual::BundleAcceleration,
    },
    /// The binary was compiled without bundled rANS support.
    #[error(
        "bundled rANS profile requires ENABLE_RANS_BUNDLES=1; rebuild with bundled support enabled"
    )]
    BundledSupportUnavailable,
}

/// Lightweight handle for processing streaming control frames and querying session state.
#[derive(Clone)]
pub struct StreamingHandle {
    inner: Arc<StreamingState>,
    key_material: Option<StreamingKeyMaterial>,
    snapshot_path: Option<PathBuf>,
    snapshot_encryptor: Option<SymmetricEncryptor<ChaCha20Poly1305>>,
    capabilities: CapabilityFlags,
    soranet_transport: Option<Arc<dyn SoranetRouteProvisionTx>>,
    soranet_defaults: Option<SoranetRouteDefaults>,
    soranet_provisioning_enabled: bool,
    soranet_provision_window_segments: u64,
    soranet_provision_queue_capacity: usize,
    soranet_provision_queue: Arc<Mutex<Option<Arc<SoranetProvisionQueue>>>>,
    sync_policy: SyncPolicy,
    entropy_mode: EntropyMode,
    bundle_width: u8,
    bundle_accel: actual::BundleAcceleration,
    bundle_tables: Arc<BundleAnsTables>,
    bundle_tables_hash: Hash,
    #[cfg(feature = "telemetry")]
    telemetry: Option<StreamingTelemetry>,
}

#[derive(Clone, Debug)]
struct SyncPolicy {
    enabled: bool,
    observe_only: bool,
    min_window_ms: u16,
    ewma_threshold_ms: u16,
    hard_cap_ms: u16,
}

impl SyncPolicy {
    const fn disabled() -> Self {
        Self {
            enabled: false,
            observe_only: true,
            min_window_ms: 0,
            ewma_threshold_ms: u16::MAX,
            hard_cap_ms: u16::MAX,
        }
    }

    fn from_config(config: actual::StreamingSync) -> Self {
        Self {
            enabled: config.enabled,
            observe_only: config.observe_only,
            min_window_ms: config.min_window_ms,
            ewma_threshold_ms: config.ewma_threshold_ms,
            hard_cap_ms: config.hard_cap_ms,
        }
    }

    fn violation(&self, diagnostics: &SyncDiagnostics) -> Option<SyncViolation> {
        if !self.enabled {
            return None;
        }
        if diagnostics.window_ms < self.min_window_ms {
            return None;
        }
        if diagnostics.max_av_drift_ms > self.hard_cap_ms {
            return Some(SyncViolation::HardCap {
                observed_ms: diagnostics.max_av_drift_ms,
                hard_cap_ms: self.hard_cap_ms,
                window_ms: diagnostics.window_ms,
            });
        }
        let ewma_abs = diagnostics.ewma_av_drift_ms.unsigned_abs();
        if ewma_abs > self.ewma_threshold_ms {
            return Some(SyncViolation::Ewma {
                ewma_ms: ewma_abs,
                threshold_ms: self.ewma_threshold_ms,
                window_ms: diagnostics.window_ms,
            });
        }
        None
    }

    fn observe_only(&self) -> bool {
        self.observe_only
    }
}

/// Parameters required to construct a signed key-update frame.
pub struct KeyUpdateSpec<'suite> {
    /// Identifier of the session being updated.
    pub session_id: Hash,
    /// Encryption suite negotiated for the session.
    pub suite: &'suite EncryptionSuite,
    /// Protocol version carried alongside the frame.
    pub protocol_version: u16,
    /// Monotonic key counter used for replay protection.
    pub key_counter: u64,
}

impl fmt::Debug for StreamingHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let viewer_sessions = self
            .inner
            .viewer_sessions
            .read()
            .map(|map| map.len())
            .unwrap_or_default();
        let publisher_sessions = self
            .inner
            .publisher_sessions
            .read()
            .map(|map| map.len())
            .unwrap_or_default();
        let mut debug = f.debug_struct("StreamingHandle");
        debug
            .field("viewer_sessions", &viewer_sessions)
            .field("publisher_sessions", &publisher_sessions)
            .field(
                "key_material",
                &self.key_material.as_ref().map(|_| "configured"),
            )
            .field("snapshot_path", &self.snapshot_path)
            .field(
                "snapshot_encryptor",
                &self.snapshot_encryptor.as_ref().map(|_| "configured"),
            )
            .field(
                "capabilities_bits",
                &format_args!("{:#010x}", self.capabilities.bits()),
            );
        debug
            .field("entropy_mode", &self.entropy_mode)
            .field("bundle_width", &self.bundle_width)
            .field("bundle_accel", &self.bundle_accel)
            .field(
                "bundle_tables_precision_bits",
                &self.bundle_tables.precision_bits(),
            );
        debug.field(
            "bundle_tables_checksum",
            &hex::encode(self.bundle_tables_hash),
        );
        debug.field(
            "soranet_transport",
            &self.soranet_transport.as_ref().map(|_| "configured"),
        );
        debug.field(
            "soranet_defaults",
            &self.soranet_defaults.as_ref().map(|defaults| {
                if defaults.enabled {
                    "configured"
                } else {
                    "disabled"
                }
            }),
        );
        debug.field(
            "soranet_provisioning_enabled",
            &self.soranet_provisioning_enabled,
        );
        debug.field(
            "soranet_provision_window_segments",
            &self.soranet_provision_window_segments,
        );
        debug.field(
            "soranet_provision_queue_capacity",
            &self.soranet_provision_queue_capacity,
        );
        debug.field("sync_policy", &self.sync_policy);
        #[cfg(feature = "telemetry")]
        debug.field("telemetry", &self.telemetry.as_ref().map(|_| "configured"));
        debug.finish_non_exhaustive()
    }
}

impl StreamingHandle {
    /// Construct a new, empty streaming state handle.
    #[must_use]
    pub fn new() -> Self {
        let tables = default_bundle_tables();
        let tables_hash = tables.checksum();
        Self {
            inner: Arc::new(StreamingState::new()),
            key_material: None,
            snapshot_path: None,
            snapshot_encryptor: None,
            capabilities: CapabilityFlags::from_bits(config_defaults::streaming::FEATURE_BITS)
                .insert(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
            soranet_transport: None,
            soranet_defaults: None,
            soranet_provisioning_enabled: config_defaults::streaming::soranet::ENABLED,
            soranet_provision_window_segments:
                config_defaults::streaming::soranet::PROVISION_WINDOW_SEGMENTS,
            soranet_provision_queue_capacity: Self::soranet_queue_capacity_from_config(
                config_defaults::streaming::soranet::PROVISION_QUEUE_CAPACITY,
            ),
            soranet_provision_queue: Arc::new(Mutex::new(None)),
            sync_policy: SyncPolicy::disabled(),
            entropy_mode: EntropyMode::RansBundled,
            bundle_width: config_defaults::streaming::codec::bundle_width(),
            bundle_accel: actual::BundleAcceleration::None,
            bundle_tables: tables,
            bundle_tables_hash: tables_hash,
            #[cfg(feature = "telemetry")]
            telemetry: None,
        }
    }

    /// Construct a streaming handle preloaded with node key material.
    #[must_use]
    pub fn with_key_material(key_material: StreamingKeyMaterial) -> Self {
        let tables = default_bundle_tables();
        let tables_hash = tables.checksum();
        Self {
            inner: Arc::new(StreamingState::new()),
            key_material: Some(key_material),
            snapshot_path: None,
            snapshot_encryptor: None,
            capabilities: CapabilityFlags::from_bits(config_defaults::streaming::FEATURE_BITS)
                .insert(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
            soranet_transport: None,
            soranet_defaults: None,
            soranet_provisioning_enabled: config_defaults::streaming::soranet::ENABLED,
            soranet_provision_window_segments:
                config_defaults::streaming::soranet::PROVISION_WINDOW_SEGMENTS,
            soranet_provision_queue_capacity: Self::soranet_queue_capacity_from_config(
                config_defaults::streaming::soranet::PROVISION_QUEUE_CAPACITY,
            ),
            soranet_provision_queue: Arc::new(Mutex::new(None)),
            sync_policy: SyncPolicy::disabled(),
            entropy_mode: EntropyMode::RansBundled,
            bundle_width: config_defaults::streaming::codec::bundle_width(),
            bundle_accel: actual::BundleAcceleration::None,
            bundle_tables: tables,
            bundle_tables_hash: tables_hash,
            #[cfg(feature = "telemetry")]
            telemetry: None,
        }
    }

    /// Apply the sync enforcement policy derived from configuration.
    pub fn apply_sync_config(&mut self, config: &actual::StreamingSync) {
        self.sync_policy = SyncPolicy::from_config(*config);
    }

    /// Override the sync policy during tests.
    #[cfg(test)]
    #[must_use]
    fn with_sync_policy(mut self, policy: SyncPolicy) -> Self {
        self.sync_policy = policy;
        self
    }

    /// Apply entropy-coder toggles derived from configuration.
    ///
    /// # Errors
    ///
    /// Returns an error if the configured bundle tables cannot be loaded.
    pub fn apply_codec_config(
        &mut self,
        config: &actual::StreamingCodec,
    ) -> Result<(), StreamingCodecConfigError> {
        if !BUNDLED_RANS_BUILD_AVAILABLE {
            return Err(StreamingCodecConfigError::BundledSupportUnavailable);
        }
        self.entropy_mode = config.entropy_mode;
        self.bundle_accel = config.bundle_accel;
        if self.bundle_accel == actual::BundleAcceleration::Gpu && !BUNDLED_RANS_GPU_BUILD_AVAILABLE
        {
            return Err(StreamingCodecConfigError::BundleAccelerationUnavailable {
                requested: self.bundle_accel,
            });
        }
        let tables = load_bundle_tables_from_toml(&config.rans_tables_path).map_err(|source| {
            StreamingCodecConfigError::BundleTables {
                path: config.rans_tables_path.clone(),
                source,
            }
        })?;
        if config.bundle_width > tables.max_width() {
            return Err(StreamingCodecConfigError::BundleWidth {
                requested: config.bundle_width,
                available: tables.max_width(),
            });
        }
        self.bundle_width = config.bundle_width.min(tables.max_width());
        self.bundle_tables = Arc::clone(&tables);
        self.bundle_tables_hash = tables.checksum();
        self.capabilities = self
            .capabilities
            .insert(CapabilityFlags::FEATURE_ENTROPY_BUNDLED);
        self.capabilities = self.capabilities.remove(BUNDLE_ACCEL_CAPABILITY_MASK);
        let accel_mask = self.bundle_accel_capability_mask();
        if accel_mask != 0 {
            self.capabilities = self.capabilities.insert(accel_mask);
        }
        Ok(())
    }

    /// Builder-style variant of [`apply_codec_config`].
    ///
    /// # Errors
    ///
    /// Propagates errors emitted by [`apply_codec_config`].
    pub fn with_codec_config(
        mut self,
        config: &actual::StreamingCodec,
    ) -> Result<Self, StreamingCodecConfigError> {
        self.apply_codec_config(config)?;
        Ok(self)
    }

    /// Override the advertised capability flags using a builder-style API.
    #[must_use]
    pub fn with_capabilities(mut self, capabilities: CapabilityFlags) -> Self {
        self.capabilities = self.normalize_viewer_feature_bits(capabilities);
        self
    }

    /// Update the advertised capability flags in place.
    pub fn set_capabilities(&mut self, capabilities: CapabilityFlags) {
        self.capabilities = self.normalize_viewer_feature_bits(capabilities);
    }

    /// Install a `SoraNet` circuit transport that receives blinded route metadata.
    pub fn set_soranet_transport(&mut self, transport: Option<Arc<dyn SoranetRouteProvisionTx>>) {
        self.soranet_transport = transport;
    }

    fn soranet_queue_capacity_from_config(capacity: u64) -> usize {
        usize::try_from(capacity).unwrap_or(usize::MAX).max(1)
    }

    fn ensure_soranet_provision_queue(
        &self,
    ) -> Result<Arc<SoranetProvisionQueue>, StreamingProcessError> {
        let mut guard = self
            .soranet_provision_queue
            .lock()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        if let Some(queue) = guard.as_ref() {
            return Ok(Arc::clone(queue));
        }
        #[cfg(feature = "telemetry")]
        let queue = Arc::new(SoranetProvisionQueue::new(
            Arc::clone(&self.inner),
            self.soranet_provision_queue_capacity,
            self.telemetry.clone(),
        ));
        #[cfg(not(feature = "telemetry"))]
        let queue = Arc::new(SoranetProvisionQueue::new(
            Arc::clone(&self.inner),
            self.soranet_provision_queue_capacity,
        ));
        *guard = Some(Arc::clone(&queue));
        Ok(queue)
    }

    /// Attach a `SoraNet` transport using a builder-style API.
    #[must_use]
    pub fn with_soranet_transport(mut self, transport: Arc<dyn SoranetRouteProvisionTx>) -> Self {
        self.soranet_transport = Some(transport);
        self
    }

    /// Hash of the currently configured bundle tables.
    #[must_use]
    pub fn bundle_tables_checksum(&self) -> Hash {
        self.bundle_tables_hash
    }

    /// Clone the currently configured bundle table set.
    #[must_use]
    pub fn bundle_tables(&self) -> Arc<BundleAnsTables> {
        Arc::clone(&self.bundle_tables)
    }

    fn bundle_accel_capability_mask(&self) -> u32 {
        match self.bundle_accel {
            actual::BundleAcceleration::None => 0,
            actual::BundleAcceleration::CpuSimd => BUNDLE_ACCEL_CPU_SIMD_BIT,
            actual::BundleAcceleration::Gpu => BUNDLE_ACCEL_GPU_BIT,
        }
    }

    #[cfg_attr(not(feature = "quic"), allow(dead_code))]
    fn bundled_entropy_required(&self) -> bool {
        self.entropy_mode.is_bundled()
    }

    #[cfg_attr(not(feature = "quic"), allow(dead_code))]
    fn normalize_viewer_feature_bits(&self, bits: CapabilityFlags) -> CapabilityFlags {
        let bits = bits.insert(CapabilityFlags::FEATURE_ENTROPY_BUNDLED);
        self.normalize_bundle_accel_bits(bits)
    }

    fn normalize_bundle_accel_bits(&self, bits: CapabilityFlags) -> CapabilityFlags {
        let cleared = bits.remove(BUNDLE_ACCEL_CAPABILITY_MASK);
        let mask = self.bundle_accel_capability_mask();
        if mask == 0 {
            cleared
        } else {
            cleared.insert(mask)
        }
    }

    fn ensure_manifest_entropy_mode_supported(
        &self,
        manifest: &ManifestV1,
    ) -> Result<(), StreamingProcessError> {
        if !manifest.entropy_mode.is_bundled() {
            return Err(StreamingProcessError::ManifestEntropyModeUnsupported {
                configured: self.entropy_mode,
                manifest: manifest.entropy_mode,
            });
        }
        if !self.entropy_mode.is_bundled() {
            return Err(StreamingProcessError::ManifestEntropyModeUnsupported {
                configured: self.entropy_mode,
                manifest: manifest.entropy_mode,
            });
        }
        let expected = self.bundle_tables_checksum();
        if manifest.entropy_tables_checksum != Some(expected) {
            return Err(StreamingProcessError::ManifestEntropyTablesMismatch {
                expected,
                found: manifest.entropy_tables_checksum,
            });
        }
        Ok(())
    }

    fn ensure_manifest_entropy_mode_negotiated(
        &self,
        peer_id: &PeerId,
        manifest: &ManifestV1,
    ) -> Result<(), StreamingProcessError> {
        if !manifest.entropy_mode.is_bundled() {
            return Err(StreamingProcessError::ManifestEntropyModeUnsupported {
                configured: self.entropy_mode,
                manifest: manifest.entropy_mode,
            });
        }
        let negotiated = self.negotiated_capabilities(peer_id).ok_or_else(|| {
            StreamingProcessError::MissingTransportCapabilities {
                peer: peer_id.clone(),
            }
        })?;
        if !negotiated.contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED) {
            return Err(StreamingProcessError::ManifestEntropyModeNotNegotiated {
                peer: peer_id.clone(),
                manifest: manifest.entropy_mode,
                negotiated_bits: negotiated.bits(),
            });
        }
        let accel_mask = self.bundle_accel_capability_mask();
        if accel_mask != 0 && !negotiated.contains(accel_mask) {
            return Err(StreamingProcessError::ManifestAccelerationNotNegotiated {
                peer: peer_id.clone(),
                required: self.bundle_accel,
                negotiated_bits: negotiated.bits(),
            });
        }
        Ok(())
    }

    /// Install default `SoraNet` routing metadata applied to privacy routes lacking explicit values.
    #[allow(dead_code)]
    pub(crate) fn set_soranet_defaults(&mut self, defaults: Option<SoranetRouteDefaults>) {
        self.soranet_defaults = defaults;
    }

    /// Attach `SoraNet` defaults using a builder-style API.
    #[must_use]
    #[allow(dead_code)]
    pub(crate) fn with_soranet_defaults(mut self, defaults: SoranetRouteDefaults) -> Self {
        self.soranet_defaults = Some(defaults);
        self
    }

    /// Apply `SoraNet` defaults derived from configuration.
    pub fn set_soranet_config(&mut self, config: &actual::StreamingSoranet) {
        self.soranet_provisioning_enabled = config.enabled;
        self.soranet_provision_window_segments = config.provision_window_segments;
        self.soranet_provision_queue_capacity =
            Self::soranet_queue_capacity_from_config(config.provision_queue_capacity);
        if config.enabled {
            self.soranet_defaults = Some(SoranetRouteDefaults::from(config));
        } else {
            self.soranet_defaults = None;
        }
    }

    /// Apply `SoraNet` defaults in a builder-style fashion.
    #[must_use]
    pub fn with_soranet_config(mut self, config: &actual::StreamingSoranet) -> Self {
        self.set_soranet_config(config);
        self
    }

    /// Apply crypto configuration gating to the advertised capability mask.
    pub fn apply_crypto_config(&mut self, crypto: &actual::Crypto) {
        #[cfg(feature = "sm")]
        {
            if crypto.sm_helpers_enabled() {
                self.capabilities = self
                    .capabilities
                    .insert(CapabilityFlags::FEATURE_SM_TRANSACTIONS);
            } else {
                self.capabilities = self
                    .capabilities
                    .remove(CapabilityFlags::FEATURE_SM_TRANSACTIONS);
            }
        }
        #[cfg(not(feature = "sm"))]
        {
            let _ = crypto;
            self.capabilities = self
                .capabilities
                .remove(CapabilityFlags::FEATURE_SM_TRANSACTIONS);
        }
    }

    /// Install a telemetry sink used to emit streaming metrics.
    #[cfg(feature = "telemetry")]
    #[must_use]
    pub fn with_telemetry(mut self, telemetry: StreamingTelemetry) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    /// Return the configured streaming telemetry handle, if any.
    #[cfg(feature = "telemetry")]
    #[must_use]
    pub fn telemetry_handle(&self) -> Option<StreamingTelemetry> {
        self.telemetry.clone()
    }

    /// Return the capability flags currently advertised by this handle.
    #[must_use]
    pub fn capabilities(&self) -> CapabilityFlags {
        self.capabilities
    }

    /// Attach a snapshot path so session state is persisted to disk automatically.
    #[must_use]
    pub fn with_snapshot_path(mut self, path: PathBuf) -> Self {
        self.snapshot_path = Some(path);
        self
    }

    /// Configure the encryption key used when persisting or loading snapshots.
    ///
    /// # Errors
    ///
    /// Returns [`EncryptionError`] if the provided key has the wrong length for the cipher.
    pub fn with_snapshot_encryption_key(
        mut self,
        key: &SessionKey,
    ) -> Result<Self, EncryptionError> {
        self.set_snapshot_encryption_key(key)?;
        Ok(self)
    }

    /// Install or update the snapshot path after construction.
    pub fn set_snapshot_path(&mut self, path: PathBuf) {
        self.snapshot_path = Some(path);
    }

    /// Install or update the snapshot encryption key after construction.
    ///
    /// # Errors
    ///
    /// Returns [`EncryptionError`] if the provided key has the wrong length for the cipher.
    pub fn set_snapshot_encryption_key(&mut self, key: &SessionKey) -> Result<(), EncryptionError> {
        let encryptor = SymmetricEncryptor::<ChaCha20Poly1305>::new_from_session_key(key)?;
        self.snapshot_encryptor = Some(encryptor);
        Ok(())
    }

    /// Return the configured snapshot path if persistence is enabled.
    #[must_use]
    pub fn snapshot_path(&self) -> Option<&Path> {
        self.snapshot_path.as_deref()
    }

    /// Process an incoming control frame from the given peer.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError`] if session state is poisoned or frame verification fails.
    pub fn process_control_frame(
        &self,
        peer: &Peer,
        frame: &ControlFrame,
    ) -> Result<(), StreamingProcessError> {
        let mut persist = false;
        match frame {
            ControlFrame::KeyUpdate(update) => {
                self.handle_key_update(peer, update)?;
                persist = true;
            }
            ControlFrame::ContentKeyUpdate(update) => {
                self.handle_content_key_update(peer, update)?;
                persist = true;
            }
            ControlFrame::FeedbackHint(hint) => {
                self.handle_feedback_hint(peer, hint)?;
                persist = true;
            }
            ControlFrame::ReceiverReport(report) => {
                self.handle_receiver_report(peer, report)?;
                persist = true;
            }
            ControlFrame::ManifestAnnounce(frame) => {
                self.validate_manifest_transport_capabilities(peer.id(), &frame.manifest)?;
                self.validate_manifest_ticket_and_routes(&frame.manifest)?;
            }
            ControlFrame::PrivacyRouteAck(frame) => {
                self.record_privacy_route_ack(&frame.route_id)?;
            }
            _ => {}
        }
        if persist {
            self.try_persist_snapshots();
        }
        Ok(())
    }

    /// Build a signed `KeyUpdate` frame for the given peer and role.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::StatePoisoned`] if the session map lock is poisoned or
    /// propagates lower-level handshake errors surfaced while constructing the frame.
    pub fn build_key_update(
        &self,
        peer: &Peer,
        role: CapabilityRole,
        spec: &KeyUpdateSpec<'_>,
        signer: &PrivateKey,
    ) -> Result<KeyUpdate, StreamingProcessError> {
        let frame = self.with_session(peer, role, |session| {
            session.build_key_update(
                spec.session_id,
                spec.suite,
                spec.protocol_version,
                spec.key_counter,
                signer,
            )
        })?;
        self.try_persist_snapshots();
        Ok(frame)
    }

    /// Build a signed `KeyUpdate` frame using the configured key material.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::MissingKeyMaterial`] if no key material was provided when
    /// constructing the handle, or propagates handshake/key-material failures.
    pub fn build_key_update_with_material(
        &self,
        peer: &Peer,
        role: CapabilityRole,
        spec: &KeyUpdateSpec<'_>,
    ) -> Result<KeyUpdate, StreamingProcessError> {
        let material = self
            .key_material
            .as_ref()
            .ok_or(StreamingProcessError::MissingKeyMaterial)?;
        let frame = self.with_session(peer, role, |session| {
            material.build_key_update(
                session,
                spec.session_id,
                spec.suite,
                spec.protocol_version,
                spec.key_counter,
            )
        })?;
        self.try_persist_snapshots();
        Ok(frame)
    }

    /// Build a `ContentKeyUpdate` frame for the given viewer peer.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::StatePoisoned`] if the session map lock is poisoned or
    /// propagates handshake errors when the underlying session has not negotiated transport keys.
    pub fn build_content_key_update(
        &self,
        peer: &Peer,
        gck_plaintext: &[u8],
        content_key_id: u64,
        valid_from_segment: u64,
    ) -> Result<ContentKeyUpdate, StreamingProcessError> {
        let frame = self.with_session(peer, CapabilityRole::Publisher, |session| {
            session.build_content_key_update(gck_plaintext, content_key_id, valid_from_segment)
        })?;
        self.try_persist_snapshots();
        Ok(frame)
    }

    /// Record the negotiated transport capabilities for a peer session.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::StatePoisoned`] if the session map lock is poisoned.
    pub fn record_transport_capabilities(
        &self,
        peer: &Peer,
        role: CapabilityRole,
        resolution: TransportCapabilityResolution,
    ) -> Result<(), StreamingProcessError> {
        self.with_session(peer, role, |session| {
            session.record_transport_capabilities(resolution)
        })?;
        self.try_persist_snapshots();
        Ok(())
    }

    /// Record the negotiated feature flags for a peer session.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::StatePoisoned`] if the session map lock is poisoned.
    pub fn record_negotiated_capabilities(
        &self,
        peer: &Peer,
        role: CapabilityRole,
        capabilities: CapabilityFlags,
    ) -> Result<(), StreamingProcessError> {
        self.with_session(peer, role, |session| {
            session.record_capabilities(capabilities);
            Ok(())
        })?;
        self.try_persist_snapshots();
        Ok(())
    }

    fn convert_privacy_relay(relay: &StreamingPrivacyRelay) -> PrivacyRelay {
        PrivacyRelay {
            relay_id: relay.relay_id,
            endpoint: relay.endpoint.clone(),
            key_fingerprint: relay.key_fingerprint,
            capabilities: PrivacyCapabilities::from_bits(relay.capabilities_bits),
        }
    }

    fn convert_privacy_route(route: &StreamingPrivacyRoute) -> PrivacyRoute {
        PrivacyRoute::from(route)
    }

    /// Register or replace the streaming capability ticket and associated privacy routes for a
    /// stream.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::DuplicatePrivacyRoute`] when the provided route list
    /// contains duplicate identifiers or when a route is already linked to a different stream,
    /// [`StreamingProcessError::DuplicateTicketNullifier`] if the ticket nullifier collides with an
    /// existing stream, or [`StreamingProcessError::StatePoisoned`] when internal locks are
    /// poisoned.
    pub fn register_stream_ticket(
        &self,
        ready: &StreamingTicketReady,
        routes: Vec<StreamingPrivacyRoute>,
    ) -> Result<(), StreamingProcessError> {
        let stream_id = stream_hash_from_crypto(ready.stream_id());
        let mut routes = routes;
        if let Some(defaults) = self.soranet_defaults.as_ref() {
            for route in &mut routes {
                defaults.populate(&stream_id, route);
            }
        }
        let ticket_nullifier = stream_hash_from_crypto(ready.ticket().nullifier());

        let mut route_index = self
            .inner
            .route_index
            .write()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        let mut tickets = self
            .inner
            .stream_tickets
            .write()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        let mut nullifiers = self
            .inner
            .ticket_nullifiers
            .write()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;

        if let Some(previous) = tickets.remove(&stream_id) {
            for route_id in previous.order {
                route_index.remove(&route_id);
            }
            let previous_nullifier = stream_hash_from_crypto(previous.ticket.nullifier());
            nullifiers.remove(&previous_nullifier);
        }

        if let Some(existing_stream) = nullifiers.get(&ticket_nullifier) {
            if *existing_stream != stream_id {
                return Err(StreamingProcessError::DuplicateTicketNullifier {
                    nullifier: ticket_nullifier,
                    stream: *existing_stream,
                });
            }
        }

        let mut seen = BTreeSet::new();
        for route in &routes {
            let route_id = route.route_id;
            if !seen.insert(route_id) {
                return Err(StreamingProcessError::DuplicatePrivacyRoute {
                    route_id,
                    stream: stream_id,
                });
            }
        }

        for route in &routes {
            let route_id = route.route_id;
            if let Some(owner) = route_index.get(&route_id) {
                if *owner != stream_id {
                    return Err(StreamingProcessError::DuplicatePrivacyRoute {
                        route_id,
                        stream: *owner,
                    });
                }
            }
        }

        let mut order = Vec::with_capacity(routes.len());
        let mut route_states = BTreeMap::new();
        for route in routes {
            if let Some(envelope) = route.ticket_envelope() {
                let route_id = route.route_id;
                envelope.verify_commitment().map_err(|error| {
                    StreamingProcessError::TicketEnvelopeInvalid {
                        route_id,
                        source: error,
                    }
                })?;
            }
            let route_id = route.route_id;
            route_index.insert(route_id, stream_id);
            order.push(route_id);
            route_states.insert(
                route_id,
                RouteProvisionState {
                    route,
                    last_provisioned_segment: None,
                    acked: false,
                },
            );
        }

        nullifiers.insert(ticket_nullifier, stream_id);
        tickets.insert(
            stream_id,
            StreamTicketState {
                domain: ready.domain().clone(),
                ticket: ready.ticket().clone(),
                routes: route_states,
                order,
            },
        );

        Ok(())
    }

    /// Remove a stream ticket and its associated privacy routes from state.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::MissingStreamTicket`] if the stream does not have a ticket
    /// registered.
    pub fn unregister_stream_ticket(&self, stream_id: &Hash) -> Result<(), StreamingProcessError> {
        let mut route_index = self
            .inner
            .route_index
            .write()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        let mut tickets = self
            .inner
            .stream_tickets
            .write()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        let mut nullifiers = self
            .inner
            .ticket_nullifiers
            .write()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        let Some(state) = tickets.remove(stream_id) else {
            return Err(StreamingProcessError::MissingStreamTicket { stream: *stream_id });
        };
        let nullifier = stream_hash_from_crypto(state.ticket.nullifier());
        for route_id in state.order {
            route_index.remove(&route_id);
        }
        nullifiers.remove(&nullifier);
        Ok(())
    }

    fn queue_privacy_route_updates_for_manifest(
        &self,
        manifest: &ManifestV1,
    ) -> Result<(), StreamingProcessError> {
        if !self.soranet_provisioning_enabled {
            return Ok(());
        }
        let valid_from_segment = manifest.segment_number;
        let valid_until_segment = self.privacy_route_window_end(valid_from_segment);
        self.queue_privacy_route_updates(
            &manifest.stream_id,
            manifest.content_key_id,
            valid_from_segment,
            valid_until_segment,
        )
    }

    /// Prepare `PrivacyRouteUpdate` frames to provision exit relays for the given stream.
    ///
    /// This method updates the local provisioning state but does not perform any transport I/O.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::MissingStreamTicket`] if the stream does not have a
    /// registered ticket or [`StreamingProcessError::PrivacyRouteExpired`] when a route has
    /// exceeded its validity window.
    pub fn prepare_privacy_route_updates_for_manifest(
        &self,
        manifest: &ManifestV1,
    ) -> Result<Vec<PreparedPrivacyRouteUpdate>, StreamingProcessError> {
        if !self.soranet_provisioning_enabled {
            return Ok(Vec::new());
        }
        let valid_from_segment = manifest.segment_number;
        let valid_until_segment = self.privacy_route_window_end(valid_from_segment);
        self.prepare_privacy_route_updates(
            &manifest.stream_id,
            manifest.content_key_id,
            valid_from_segment,
            valid_until_segment,
        )
    }

    fn privacy_route_window_end(&self, segment_number: u64) -> u64 {
        let window = self.soranet_provision_window_segments.max(1);
        let window_start = segment_number / window * window;
        window_start.saturating_add(window - 1)
    }

    fn queue_privacy_route_updates(
        &self,
        stream_id: &Hash,
        content_key_id: u64,
        valid_from_segment: u64,
        valid_until_segment: u64,
    ) -> Result<(), StreamingProcessError> {
        let pending_updates = self.pending_privacy_route_updates(
            stream_id,
            content_key_id,
            valid_from_segment,
            valid_until_segment,
        )?;
        if pending_updates.is_empty() {
            return Ok(());
        }
        let transport = self.soranet_transport.clone();
        let mut queue: Option<Arc<SoranetProvisionQueue>> = None;
        for pending in pending_updates {
            let route_id = pending.prepared.update.route_id;
            let stream_id = pending.prepared.update.stream_id;
            let expiry = pending.expiry;
            if let Some(transport) = transport.as_ref() {
                if pending.prepared.update.soranet.is_some() {
                    let provisioner = if let Some(existing) = queue.as_ref() {
                        Arc::clone(existing)
                    } else {
                        let created = self.ensure_soranet_provision_queue()?;
                        queue = Some(Arc::clone(&created));
                        created
                    };
                    if let Err(err) = provisioner.enqueue(SoranetProvisionJob {
                        transport: Arc::clone(transport),
                        update: pending.prepared.update.clone(),
                        exit_relay: pending.prepared.exit_relay.clone(),
                        expiry,
                    }) {
                        let reason = match err {
                            mpsc::TrySendError::Full(_) => "full",
                            mpsc::TrySendError::Disconnected(_) => "disconnected",
                        };
                        #[cfg(feature = "telemetry")]
                        if let Some(telemetry) = &self.telemetry {
                            telemetry.inc_soranet_provision_queue_drop(reason);
                        }
                        let message = match reason {
                            "full" => "soranet provision queue full",
                            _ => "soranet provision queue disconnected",
                        };
                        return Err(StreamingProcessError::SoranetProvision {
                            route_id,
                            source: SoranetTransportError::new(message),
                        });
                    }
                }
            }
            handle_provisioned_state_update(
                self.mark_privacy_route_provisioned(&stream_id, &route_id, expiry),
                stream_id,
                route_id,
            )?;
        }
        Ok(())
    }

    /// Prepare `PrivacyRouteUpdate` frames to provision exit relays for the given stream.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::MissingStreamTicket`] if the stream does not have a
    /// registered ticket or [`StreamingProcessError::PrivacyRouteExpired`] when a route has
    /// exceeded its validity window.
    pub fn prepare_privacy_route_updates(
        &self,
        stream_id: &Hash,
        content_key_id: u64,
        valid_from_segment: u64,
        valid_until_segment: u64,
    ) -> Result<Vec<PreparedPrivacyRouteUpdate>, StreamingProcessError> {
        let pending_updates = self.pending_privacy_route_updates(
            stream_id,
            content_key_id,
            valid_from_segment,
            valid_until_segment,
        )?;
        let mut updates = Vec::with_capacity(pending_updates.len());
        for pending in pending_updates {
            handle_provisioned_state_update(
                self.mark_privacy_route_provisioned(
                    &pending.prepared.update.stream_id,
                    &pending.prepared.update.route_id,
                    pending.expiry,
                ),
                pending.prepared.update.stream_id,
                pending.prepared.update.route_id,
            )?;
            updates.push(pending.prepared);
        }

        Ok(updates)
    }

    fn pending_privacy_route_updates(
        &self,
        stream_id: &Hash,
        content_key_id: u64,
        valid_from_segment: u64,
        valid_until_segment: u64,
    ) -> Result<Vec<PendingPrivacyRouteUpdate>, StreamingProcessError> {
        let (pending_updates, expired_route, has_viable_route) = {
            let mut tickets = self
                .inner
                .stream_tickets
                .write()
                .map_err(|_| StreamingProcessError::StatePoisoned)?;
            let Some(state) = tickets.get_mut(stream_id) else {
                return Err(StreamingProcessError::MissingStreamTicket { stream: *stream_id });
            };

            let mut pending = Vec::new();
            let mut expired_route: Option<(Hash, u64)> = None;
            let mut has_viable_route = false;
            for route_id in &state.order {
                let Some(route_state) = state.routes.get_mut(route_id) else {
                    continue;
                };
                let expiry_segment = route_state.route.expiry_segment;
                if expiry_segment < valid_from_segment {
                    expired_route = Some((route_state.route.route_id, expiry_segment));
                    continue;
                }
                has_viable_route = true;
                let expiry = std::cmp::min(expiry_segment, valid_until_segment);
                if expiry < valid_from_segment {
                    continue;
                }
                let needs_update = match route_state.last_provisioned_segment {
                    None => true,
                    Some(last) if expiry > last => true,
                    Some(_) if !route_state.acked => true,
                    _ => false,
                };
                if needs_update {
                    let route_id = route_state.route.route_id;
                    let prepared = PreparedPrivacyRouteUpdate {
                        exit_relay: Self::convert_privacy_relay(route_state.route.exit()),
                        update: PrivacyRouteUpdate {
                            route_id,
                            stream_id: *stream_id,
                            content_key_id,
                            valid_from_segment,
                            valid_until_segment: expiry,
                            exit_token: route_state.route.ticket_exit().clone(),
                            soranet: Self::convert_privacy_route(&route_state.route).soranet,
                        },
                    };
                    pending.push(PendingPrivacyRouteUpdate { prepared, expiry });
                }
            }

            (pending, expired_route, has_viable_route)
        };

        if !has_viable_route {
            if let Some((route_id, expiry)) = expired_route {
                return Err(StreamingProcessError::PrivacyRouteExpired {
                    route_id,
                    expiry_segment: expiry,
                    requested_segment: valid_from_segment,
                });
            }
            return Err(StreamingProcessError::NoActivePrivacyRoutes {
                stream: *stream_id,
                segment: valid_from_segment,
            });
        }

        Ok(pending_updates)
    }

    fn mark_privacy_route_provisioned(
        &self,
        stream_id: &Hash,
        route_id: &Hash,
        expiry: u64,
    ) -> Result<(), StreamingProcessError> {
        mark_privacy_route_provisioned_in_state(self.inner.as_ref(), stream_id, route_id, expiry)
    }

    /// Record an acknowledgement emitted by an exit relay after receiving a `PrivacyRouteUpdate`.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::UnknownPrivacyRoute`] if the acknowledgement references an
    /// unregistered route.
    pub fn record_privacy_route_ack(&self, route_id: &Hash) -> Result<(), StreamingProcessError> {
        let stream_id = {
            let route_index = self
                .inner
                .route_index
                .read()
                .map_err(|_| StreamingProcessError::StatePoisoned)?;
            route_index.get(route_id).copied().ok_or(
                StreamingProcessError::UnknownPrivacyRoute {
                    route_id: *route_id,
                },
            )?
        };

        let mut tickets = self
            .inner
            .stream_tickets
            .write()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        let state = tickets
            .get_mut(&stream_id)
            .ok_or(StreamingProcessError::MissingStreamTicket { stream: stream_id })?;
        let route_state =
            state
                .routes
                .get_mut(route_id)
                .ok_or(StreamingProcessError::UnknownPrivacyRoute {
                    route_id: *route_id,
                })?;
        route_state.acked = true;
        Ok(())
    }

    fn manifest_ticket_and_routes(
        &self,
        stream_id: Hash,
        segment_number: u64,
    ) -> Result<(Hash, Vec<PrivacyRoute>), StreamingProcessError> {
        let tickets = self
            .inner
            .stream_tickets
            .read()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        let ticket_state = tickets
            .get(&stream_id)
            .ok_or(StreamingProcessError::MissingStreamTicket { stream: stream_id })?;
        let mut routes = Vec::new();
        for route_id in &ticket_state.order {
            let Some(state) = ticket_state.routes.get(route_id) else {
                continue;
            };
            if state.route.expiry_segment < segment_number {
                continue;
            }
            if !state.acked {
                return Err(StreamingProcessError::PrivacyRouteUnacknowledged {
                    route_id: state.route.route_id,
                });
            }
            routes.push(Self::convert_privacy_route(&state.route));
        }
        if routes.is_empty() {
            return Err(StreamingProcessError::NoActivePrivacyRoutes {
                stream: stream_id,
                segment: segment_number,
            });
        }
        let ticket_id = stream_hash_from_crypto(ticket_state.ticket.ticket_id());
        Ok((ticket_id, routes))
    }

    fn apply_manifest_ticket_and_routes(
        &self,
        manifest: &mut ManifestV1,
    ) -> Result<(), StreamingProcessError> {
        let stream_id = manifest.stream_id;
        let segment_number = manifest.segment_number;
        let (ticket_id, routes) = self.manifest_ticket_and_routes(stream_id, segment_number)?;
        match &manifest.public_metadata.access_policy_id {
            Some(existing) if existing != &ticket_id => {
                return Err(StreamingProcessError::TicketMismatch {
                    stream: stream_id,
                    expected: ticket_id,
                    found: Some(*existing),
                });
            }
            None => manifest.public_metadata.access_policy_id = Some(ticket_id),
            _ => {}
        }
        manifest.privacy_routes = routes;
        Ok(())
    }

    fn validate_manifest_ticket_and_routes(
        &self,
        manifest: &ManifestV1,
    ) -> Result<(), StreamingProcessError> {
        let tickets = self
            .inner
            .stream_tickets
            .read()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        let Some(ticket_state) = tickets.get(&manifest.stream_id) else {
            return Ok(());
        };

        let expected_ticket = stream_hash_from_crypto(ticket_state.ticket.ticket_id());
        match manifest.public_metadata.access_policy_id {
            Some(id) if id == expected_ticket => {}
            other => {
                return Err(StreamingProcessError::TicketMismatch {
                    stream: manifest.stream_id,
                    expected: expected_ticket,
                    found: other,
                });
            }
        }

        let mut expected_routes: Vec<PrivacyRoute> = ticket_state
            .order
            .iter()
            .filter_map(|route_id| ticket_state.routes.get(route_id))
            .map(|state| Self::convert_privacy_route(&state.route))
            .collect();
        let mut provided = manifest.privacy_routes.clone();
        expected_routes.sort_by_key(|route| route.route_id);
        provided.sort_by_key(|route| route.route_id);
        if expected_routes != provided {
            return Err(StreamingProcessError::ManifestPrivacyRoutesMismatch {
                stream: manifest.stream_id,
            });
        }

        Ok(())
    }

    fn update_route_binding_state(
        state: &mut StreamTicketState,
        binding: &StreamingRouteBinding,
    ) -> Result<(), StreamingProcessError> {
        let route_id: [u8; iroha_crypto::Hash::LENGTH] = binding.route.route_id;
        let Some(route_state) = state.routes.get_mut(&route_id) else {
            return Err(StreamingProcessError::UnknownPrivacyRoute { route_id });
        };
        route_state.route = binding.route.clone();
        route_state.last_provisioned_segment = Some(binding.valid_until_segment);
        route_state.acked = binding.acknowledged;
        Ok(())
    }

    /// Apply a streaming ticket readiness event to the in-memory state.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::MissingStreamTicket`] if the ticket has not been
    /// registered, `StreamingProcessError::DuplicatePrivacyRoute` when the payload reuses an
    /// existing route identifier, or [`StreamingProcessError::StatePoisoned`] if the internal
    /// state mutexes are poisoned.
    pub fn apply_ticket_ready(
        &self,
        ready: &StreamingTicketReady,
    ) -> Result<(), StreamingProcessError> {
        let stream_id = stream_hash_from_crypto(ready.stream_id());
        let routes: Vec<StreamingPrivacyRoute> = ready
            .routes()
            .iter()
            .map(|binding| binding.route.clone())
            .collect();
        self.register_stream_ticket(ready, routes)?;

        let mut tickets = self
            .inner
            .stream_tickets
            .write()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        let state = tickets
            .get_mut(&stream_id)
            .ok_or(StreamingProcessError::MissingStreamTicket { stream: stream_id })?;
        for binding in ready.routes() {
            Self::update_route_binding_state(state, binding)?;
        }
        Ok(())
    }

    /// Apply a streaming ticket revocation event to the in-memory state.
    /// Record a streaming ticket revocation event and drop the associated state.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::MissingStreamTicket`] when the ticket is unknown or is
    /// associated with a different domain/stream, or [`StreamingProcessError::StatePoisoned`] if
    /// the internal state mutexes are poisoned.
    pub fn apply_ticket_revoked(
        &self,
        revoked: &StreamingTicketRevoked,
    ) -> Result<(), StreamingProcessError> {
        let stream_id = stream_hash_from_crypto(revoked.stream_id());
        let ticket_id = stream_hash_from_crypto(revoked.ticket_id());
        let nullifier = stream_hash_from_crypto(revoked.nullifier());
        if let Some(state) = self
            .inner
            .stream_tickets
            .read()
            .map_err(|_| StreamingProcessError::StatePoisoned)?
            .get(&stream_id)
        {
            let expected_ticket = stream_hash_from_crypto(state.ticket.ticket_id());
            if expected_ticket != ticket_id {
                return Err(StreamingProcessError::TicketMismatch {
                    stream: stream_id,
                    expected: expected_ticket,
                    found: Some(ticket_id),
                });
            }
            if state.domain != *revoked.domain() {
                return Err(StreamingProcessError::TicketMismatch {
                    stream: stream_id,
                    expected: expected_ticket,
                    found: Some(ticket_id),
                });
            }
            let expected_nullifier = stream_hash_from_crypto(state.ticket.nullifier());
            if expected_nullifier != nullifier {
                return Err(StreamingProcessError::TicketNullifierMismatch {
                    stream: stream_id,
                    expected: expected_nullifier,
                    found: nullifier,
                });
            }
        }
        self.unregister_stream_ticket(&stream_id)
    }

    #[cfg(feature = "quic")]
    /// Perform viewer-side transport negotiation over QUIC and record the resolved capabilities.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::Transport`] if the QUIC exchange fails or
    /// [`StreamingProcessError::StatePoisoned`] if session state is poisoned.
    pub async fn negotiate_viewer_transport(
        &self,
        peer: &Peer,
        conn: &mut StreamingConnection,
        capabilities: TransportCapabilities,
        mut report: CapabilityReport,
    ) -> Result<(CapabilityAck, TransportCapabilityResolution), StreamingProcessError> {
        report.feature_bits = self.normalize_viewer_feature_bits(report.feature_bits);
        let (ack, resolution) =
            CapabilityNegotiation::viewer_handshake(conn, capabilities, report, |_| {})
                .await
                .map_err(StreamingProcessError::Transport)?;
        self.record_transport_capabilities(peer, CapabilityRole::Viewer, resolution)?;
        self.record_negotiated_capabilities(peer, CapabilityRole::Viewer, ack.negotiated_features)?;
        Ok((ack, resolution))
    }

    #[cfg(feature = "quic")]
    /// Perform publisher-side transport negotiation over QUIC, emit the resulting acknowledgement,
    /// and record the resolved capabilities.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::Transport`] if the QUIC exchange fails or
    /// [`StreamingProcessError::StatePoisoned`] if session state is poisoned.
    pub async fn negotiate_publisher_transport(
        &self,
        peer: &Peer,
        conn: &mut StreamingConnection,
        capabilities: TransportCapabilities,
    ) -> Result<(CapabilityAck, TransportCapabilityResolution), StreamingProcessError> {
        let (report, resolution) =
            CapabilityNegotiation::publisher_handshake(conn, capabilities, |_| {})
                .await
                .map_err(StreamingProcessError::Transport)?;
        let ack = self.build_capability_ack(&report, resolution)?;
        conn.send_control_frame(&ControlFrame::CapabilityAck(ack))
            .await
            .map_err(StreamingProcessError::Transport)?;
        self.record_transport_capabilities(peer, CapabilityRole::Publisher, resolution)?;
        self.record_negotiated_capabilities(
            peer,
            CapabilityRole::Publisher,
            ack.negotiated_features,
        )?;
        Ok((ack, resolution))
    }

    #[cfg(feature = "quic")]
    fn build_capability_ack(
        &self,
        report: &CapabilityReport,
        resolution: TransportCapabilityResolution,
    ) -> Result<CapabilityAck, StreamingProcessError> {
        if report.endpoint_role != CapabilityRole::Viewer {
            return Err(StreamingProcessError::InvalidCapabilityReportRole {
                expected: CapabilityRole::Viewer,
                found: report.endpoint_role,
            });
        }
        if report.protocol_version == 0 {
            return Err(StreamingProcessError::InvalidProtocolVersion {
                found: report.protocol_version,
            });
        }
        let report_bits = report.feature_bits.bits();
        let supported_bits = self.capabilities.bits();
        let viewer_requires_privacy = (report_bits & FEATURE_PRIVACY_REQUIRED) != 0;
        let publisher_advertises_privacy = (supported_bits & FEATURE_PRIVACY_PROVIDER) != 0;
        let viewer_supports_bundled = report
            .feature_bits
            .contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED);

        if viewer_requires_privacy && !publisher_advertises_privacy {
            return Err(StreamingProcessError::PrivacyOverlayUnsupported);
        }

        if self.bundled_entropy_required() && !viewer_supports_bundled {
            return Err(StreamingProcessError::BundledEntropyUnsupported);
        }

        if self.bundled_entropy_required() {
            let accel_mask = self.bundle_accel_capability_mask();
            if accel_mask != 0 && (report_bits & accel_mask) != accel_mask {
                return Err(StreamingProcessError::BundledAccelerationUnsupported {
                    required: self.bundle_accel,
                });
            }
        }

        let allowed_viewer_bits = supported_bits | FEATURE_PRIVACY_REQUIRED;
        let unsupported = report_bits & !allowed_viewer_bits;
        if unsupported != 0 {
            return Err(StreamingProcessError::UnsupportedFeatures {
                requested_bits: unsupported,
                supported_bits,
            });
        }

        let mut negotiated_bits = report_bits & supported_bits;
        negotiated_bits |= report_bits & FEATURE_PRIVACY_REQUIRED;
        if publisher_advertises_privacy {
            negotiated_bits |= FEATURE_PRIVACY_PROVIDER;
        } else {
            negotiated_bits &= !FEATURE_PRIVACY_PROVIDER;
        }

        let negotiated_features = CapabilityFlags::from_bits(negotiated_bits);

        Ok(CapabilityAck {
            stream_id: report.stream_id,
            accepted_version: report.protocol_version,
            negotiated_features,
            max_datagram_size: resolution.max_segment_datagram_size,
            dplpmtud: report.dplpmtud,
        })
    }

    fn with_session<F, R>(
        &self,
        peer: &Peer,
        role: CapabilityRole,
        mutate: F,
    ) -> Result<R, StreamingProcessError>
    where
        F: FnOnce(&mut StreamingSession) -> Result<R, HandshakeError>,
    {
        let map = self.map_for_role(role);
        let mut guard = map
            .write()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        let entry = guard.entry(peer.id().clone());
        let session = match entry {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let mut session = StreamingSession::new(role);
                if let Some(material) = &self.key_material {
                    material
                        .install_into_session(&mut session)
                        .map_err(StreamingProcessError::from)?;
                }
                entry.insert(session)
            }
        };
        mutate(session).map_err(StreamingProcessError::from)
    }

    fn map_for_role(&self, role: CapabilityRole) -> &RwLock<BTreeMap<PeerId, StreamingSession>> {
        match role {
            CapabilityRole::Publisher => &self.inner.publisher_sessions,
            CapabilityRole::Viewer => &self.inner.viewer_sessions,
        }
    }

    fn snapshot_role(
        &self,
        role: CapabilityRole,
        entries: &mut Vec<StreamingSnapshotEntry>,
    ) -> Result<(), StreamingProcessError> {
        let guard = self
            .map_for_role(role)
            .read()
            .map_err(|_| StreamingProcessError::StatePoisoned)?;
        for (peer, session) in guard.iter() {
            if let Some(snapshot) = session.snapshot_state() {
                entries.push(StreamingSnapshotEntry {
                    role,
                    peer: peer.clone(),
                    snapshot,
                });
            }
        }
        Ok(())
    }

    fn collect_snapshots(&self) -> Result<Vec<StreamingSnapshotEntry>, StreamingProcessError> {
        let mut entries = Vec::new();
        self.snapshot_role(CapabilityRole::Viewer, &mut entries)?;
        self.snapshot_role(CapabilityRole::Publisher, &mut entries)?;
        Ok(entries)
    }

    /// Persist current session snapshots to the configured path, if any.
    fn try_persist_snapshots(&self) {
        if let Err(err) = self.persist_snapshots() {
            iroha_logger::warn!(?err, "failed to persist streaming session snapshots");
        }
    }

    fn latest_gck_for_role(&self, role: CapabilityRole, peer_id: &PeerId) -> Option<Vec<u8>> {
        self.map_for_role(role).read().ok().and_then(|sessions| {
            sessions
                .get(peer_id)
                .and_then(|s| s.latest_gck().map(Vec::from))
        })
    }

    fn transport_keys_for_role(
        &self,
        role: CapabilityRole,
        peer_id: &PeerId,
    ) -> Option<TransportKeys> {
        self.map_for_role(role).read().ok().and_then(|sessions| {
            sessions
                .get(peer_id)
                .and_then(|s| s.transport_keys().copied())
        })
    }

    fn transport_capabilities_for_role(
        &self,
        role: CapabilityRole,
        peer_id: &PeerId,
    ) -> Option<TransportCapabilityResolution> {
        self.map_for_role(role).read().ok().and_then(|sessions| {
            sessions
                .get(peer_id)
                .and_then(|s| s.transport_capabilities().copied())
        })
    }

    fn capabilities_for_role(
        &self,
        role: CapabilityRole,
        peer_id: &PeerId,
    ) -> Option<CapabilityFlags> {
        self.map_for_role(role).read().ok().and_then(|sessions| {
            sessions
                .get(peer_id)
                .and_then(StreamingSession::capabilities)
        })
    }

    fn feedback_parity_for_role(&self, role: CapabilityRole, peer_id: &PeerId) -> Option<u8> {
        self.map_for_role(role).read().ok().and_then(|sessions| {
            sessions
                .get(peer_id)
                .and_then(StreamingSession::latest_feedback_parity)
        })
    }

    fn feedback_snapshot_for_role(
        &self,
        role: CapabilityRole,
        peer_id: &PeerId,
    ) -> Option<FeedbackStateSnapshot> {
        self.map_for_role(role).read().ok().and_then(|sessions| {
            sessions
                .get(peer_id)
                .and_then(StreamingSession::feedback_snapshot)
        })
    }

    /// Encode the current session snapshots and persist them to the provided path.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingSnapshotError`] if collecting the snapshots fails, no encryption key is
    /// configured, encryption fails, or the snapshots cannot be written atomically to disk.
    pub fn persist_snapshots_to_path<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<(), StreamingSnapshotError> {
        let snapshots = self.collect_snapshots()?;
        let file = StreamingSnapshotFile {
            version: SNAPSHOT_VERSION,
            entries: snapshots,
        };
        let plaintext = norito_core::to_bytes(&file).map_err(StreamingSnapshotError::Codec)?;
        let encryptor = self
            .snapshot_encryptor
            .as_ref()
            .ok_or(StreamingSnapshotError::MissingEncryptionKey)?;
        let bytes = encryptor.encrypt_easy(SNAPSHOT_AAD, &plaintext)?;
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp_path = snapshot_temp_path(path);
        {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        if let Err(err) = fs::rename(&tmp_path, path) {
            if err.kind() == io::ErrorKind::AlreadyExists {
                fs::remove_file(path)?;
                fs::rename(&tmp_path, path)?;
            } else {
                return Err(err.into());
            }
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                sync_dir(parent)?;
            }
        }
        Ok(())
    }

    /// Persist snapshots using the configured snapshot path, if any.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingSnapshotError`] from [`Self::persist_snapshots_to_path`] when snapshot
    /// persistence fails.
    pub fn persist_snapshots(&self) -> Result<(), StreamingSnapshotError> {
        self.snapshot_path
            .as_ref()
            .map_or(Ok(()), |path| self.persist_snapshots_to_path(path))
    }

    /// Load snapshots using the configured snapshot path, if any.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingSnapshotError`] from [`Self::load_snapshots_from_path`] when snapshot
    /// loading fails.
    pub fn load_snapshots(&self) -> Result<(), StreamingSnapshotError> {
        self.snapshot_path
            .as_ref()
            .map_or(Ok(()), |path| self.load_snapshots_from_path(path))
    }

    /// Load snapshots from disk, replacing any existing in-memory sessions.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingSnapshotError`] if the snapshot file cannot be read, decrypted, decoded,
    /// or validated against the expected version.
    pub fn load_snapshots_from_path<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<(), StreamingSnapshotError> {
        let path = path.as_ref();
        let tmp_path = snapshot_temp_path(path);
        let tmp_bytes = read_snapshot_bytes(&tmp_path)?;
        let main_bytes = read_snapshot_bytes(path)?;
        if tmp_bytes.is_none() && main_bytes.is_none() {
            return Ok(());
        }
        let encryptor = self
            .snapshot_encryptor
            .as_ref()
            .ok_or(StreamingSnapshotError::MissingEncryptionKey)?;
        let mut tmp_error = None;
        let mut selected = None;
        let mut used_tmp = false;

        if let Some(bytes) = tmp_bytes.as_deref() {
            match decode_snapshot_bytes(bytes, encryptor) {
                Ok(file) => {
                    used_tmp = true;
                    selected = Some(file);
                }
                Err(err) => {
                    warn!(
                        ?err,
                        path = %tmp_path.display(),
                        "streaming snapshot temp file is not usable"
                    );
                    tmp_error = Some(err);
                }
            }
        }

        if selected.is_none() {
            if let Some(bytes) = main_bytes.as_deref() {
                selected = Some(decode_snapshot_bytes(bytes, encryptor)?);
            }
        }

        if let Some(file) = selected {
            if used_tmp {
                warn!(
                    path = %tmp_path.display(),
                    "streaming snapshot temp file detected; promoting"
                );
                promote_snapshot_temp(&tmp_path, path);
            }
            self.restore_snapshots(file.entries)?;
            return Ok(());
        }

        if let Some(err) = tmp_error {
            return Err(err);
        }
        Ok(())
    }

    /// Restore snapshots into the in-memory session map, creating sessions as needed.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError`] if the session map is poisoned, installing key material
    /// fails, or restoring an individual session encounters an error.
    pub fn restore_snapshots<I>(&self, entries: I) -> Result<(), StreamingProcessError>
    where
        I: IntoIterator<Item = StreamingSnapshotEntry>,
    {
        for entry in entries {
            let map = self.map_for_role(entry.role);
            let mut guard = map
                .write()
                .map_err(|_| StreamingProcessError::StatePoisoned)?;
            let needs_install = !guard.contains_key(&entry.peer);
            let session = guard
                .entry(entry.peer.clone())
                .or_insert_with(|| StreamingSession::new(entry.role));
            if needs_install {
                if let Some(material) = &self.key_material {
                    material
                        .install_into_session(session)
                        .map_err(StreamingProcessError::from)?;
                }
            }
            session
                .restore_from_snapshot(entry.snapshot)
                .map_err(StreamingProcessError::from)?;
        }
        Ok(())
    }

    fn has_publisher_session(&self, peer_id: &PeerId) -> bool {
        self.inner
            .publisher_sessions
            .read()
            .ok()
            .is_some_and(|sessions| sessions.contains_key(peer_id))
    }

    fn handle_key_update(
        &self,
        peer: &Peer,
        update: &KeyUpdate,
    ) -> Result<(), StreamingProcessError> {
        let role = if self.has_publisher_session(peer.id()) {
            CapabilityRole::Publisher
        } else {
            CapabilityRole::Viewer
        };
        let suite = self.with_session(peer, role, |session| {
            session.process_remote_key_update(update, peer.id().public_key())?;
            Ok(session.negotiated_suite().copied())
        })?;
        #[cfg(feature = "telemetry")]
        if let (Some(telemetry), Some(suite)) = (&self.telemetry, suite) {
            telemetry.record_hpke_rekey(&suite);
        }
        #[cfg(not(feature = "telemetry"))]
        let _ = suite;
        Ok(())
    }

    fn handle_content_key_update(
        &self,
        peer: &Peer,
        update: &ContentKeyUpdate,
    ) -> Result<(), StreamingProcessError> {
        let role = if self.has_publisher_session(peer.id()) {
            CapabilityRole::Publisher
        } else {
            CapabilityRole::Viewer
        };
        let suite = self.with_session(peer, role, |session| {
            let suite = session.negotiated_suite().copied();
            session.process_content_key_update(update)?;
            Ok(suite)
        })?;
        #[cfg(feature = "telemetry")]
        if let Some(telemetry) = &self.telemetry {
            telemetry.record_content_key_update(suite.as_ref(), update);
        }
        #[cfg(not(feature = "telemetry"))]
        let _ = suite;
        Ok(())
    }

    fn handle_feedback_hint(
        &self,
        peer: &Peer,
        hint: &FeedbackHintFrame,
    ) -> Result<(), StreamingProcessError> {
        let role = if self.has_publisher_session(peer.id()) {
            CapabilityRole::Publisher
        } else {
            CapabilityRole::Viewer
        };
        self.with_session(peer, role, |session| session.process_feedback_hint(hint))
    }

    fn handle_receiver_report(
        &self,
        peer: &Peer,
        report: &ReceiverReport,
    ) -> Result<(), StreamingProcessError> {
        let parity = self.with_session(peer, CapabilityRole::Publisher, |session| {
            session.process_receiver_report(report)
        })?;
        #[cfg(feature = "telemetry")]
        if let Some(telemetry) = &self.telemetry {
            telemetry.record_fec_parity(peer.id(), parity);
            if let Some(diagnostics) = &report.sync_diagnostics {
                telemetry.record_sync_diagnostics(diagnostics);
            }
        }
        #[cfg(not(feature = "telemetry"))]
        let _ = parity;
        if let Some(diagnostics) = &report.sync_diagnostics {
            if let Some(violation) = self.sync_policy.violation(diagnostics) {
                if self.sync_policy.observe_only() {
                    warn!(
                        peer = %peer.id(),
                        ?diagnostics,
                        %violation,
                        "observed streaming A/V sync violation (observe-only)"
                    );
                } else {
                    return Err(StreamingProcessError::AudioSyncViolation {
                        peer: peer.id().clone(),
                        reason: violation,
                    });
                }
            }
        }
        Ok(())
    }

    /// Retrieve the latest unwrap key (GCK) recorded for the given peer.
    #[must_use]
    pub fn latest_gck(&self, peer_id: &PeerId) -> Option<Vec<u8>> {
        self.latest_gck_for_role(CapabilityRole::Viewer, peer_id)
            .or_else(|| self.latest_gck_for_role(CapabilityRole::Publisher, peer_id))
    }

    /// Retrieve the current transport keys for the given peer, if negotiated.
    #[must_use]
    pub fn transport_keys(&self, peer_id: &PeerId) -> Option<TransportKeysSnapshot> {
        self.transport_keys_for_role(CapabilityRole::Viewer, peer_id)
            .or_else(|| self.transport_keys_for_role(CapabilityRole::Publisher, peer_id))
            .map(TransportKeysSnapshot)
    }

    /// Retrieve the negotiated transport capability hash for the given peer, if recorded.
    #[must_use]
    pub fn transport_capabilities_hash(&self, peer_id: &PeerId) -> Option<Hash> {
        self.transport_capabilities_for_role(CapabilityRole::Viewer, peer_id)
            .or_else(|| self.transport_capabilities_for_role(CapabilityRole::Publisher, peer_id))
            .map(|resolution| resolution.capabilities_hash())
    }

    /// Retrieve the negotiated transport capabilities for the given peer, if recorded.
    #[must_use]
    pub fn transport_capabilities(
        &self,
        peer_id: &PeerId,
    ) -> Option<TransportCapabilityResolution> {
        self.transport_capabilities_for_role(CapabilityRole::Viewer, peer_id)
            .or_else(|| self.transport_capabilities_for_role(CapabilityRole::Publisher, peer_id))
    }

    /// Retrieve the negotiated capability flags for the given peer, if recorded.
    #[must_use]
    pub fn negotiated_capabilities(&self, peer_id: &PeerId) -> Option<CapabilityFlags> {
        self.capabilities_for_role(CapabilityRole::Viewer, peer_id)
            .or_else(|| self.capabilities_for_role(CapabilityRole::Publisher, peer_id))
    }

    /// Populate a `FeedbackHintFrame` with the negotiated cadence and parity budget.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::MissingFeedbackParity`] if no feedback has been recorded
    /// for the peer.
    pub fn apply_feedback_hint(
        &self,
        peer_id: &PeerId,
        manifest: &ManifestV1,
        hint: &mut FeedbackHintFrame,
    ) -> Result<(), StreamingProcessError> {
        let snapshot = self.feedback_snapshot(peer_id).ok_or_else(|| {
            StreamingProcessError::MissingFeedbackParity {
                peer: peer_id.clone(),
            }
        })?;

        hint.stream_id = manifest.stream_id;
        hint.loss_ewma_q16 = snapshot.loss_ewma_q16.unwrap_or(0);
        hint.latency_gradient_q16 = snapshot.latency_gradient_q16;
        hint.observed_rtt_ms = snapshot.observed_rtt_ms;
        hint.parity_chunks = snapshot.parity_chunks;
        if hint.report_interval_ms == 0 {
            if let Some(resolution) = self
                .transport_capabilities_for_role(CapabilityRole::Publisher, peer_id)
                .or_else(|| self.transport_capabilities_for_role(CapabilityRole::Viewer, peer_id))
            {
                hint.report_interval_ms = resolution.fec_feedback_interval_ms;
            }
        }

        Ok(())
    }

    /// Populate both the manifest capabilities hash and feedback hint frame using the negotiated
    /// session state recorded for the peer.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError`] if the peer does not have negotiated transport
    /// capabilities or an associated feedback session to derive parity hints from.
    pub fn populate_manifest(
        &self,
        peer_id: &PeerId,
        manifest: &mut ManifestV1,
        hint: &mut FeedbackHintFrame,
    ) -> Result<(), StreamingProcessError> {
        self.apply_manifest_ticket_and_routes(manifest)?;
        self.ensure_manifest_entropy_mode_supported(manifest)?;
        self.apply_manifest_transport_capabilities(peer_id, manifest)?;
        self.apply_feedback_hint(peer_id, manifest, hint)?;
        Ok(())
    }

    /// Retrieve the current parity budget inferred from viewer feedback, if available.
    #[must_use]
    pub fn feedback_parity(&self, peer_id: &PeerId) -> Option<u8> {
        self.feedback_parity_for_role(CapabilityRole::Publisher, peer_id)
            .or_else(|| self.feedback_parity_for_role(CapabilityRole::Viewer, peer_id))
    }

    /// Retrieve the aggregated feedback snapshot for a peer, if available.
    #[must_use]
    pub fn feedback_snapshot(&self, peer_id: &PeerId) -> Option<FeedbackStateSnapshot> {
        self.feedback_snapshot_for_role(CapabilityRole::Publisher, peer_id)
            .or_else(|| self.feedback_snapshot_for_role(CapabilityRole::Viewer, peer_id))
    }

    /// Populate a manifest with the negotiated transport capability hash for the peer.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::MissingTransportCapabilities`] if negotiation has not
    /// completed for the specified peer.
    pub fn apply_manifest_transport_capabilities(
        &self,
        peer_id: &PeerId,
        manifest: &mut ManifestV1,
    ) -> Result<(), StreamingProcessError> {
        self.ensure_manifest_entropy_mode_negotiated(peer_id, manifest)?;
        let hash = self.transport_capabilities_hash(peer_id).ok_or_else(|| {
            StreamingProcessError::MissingTransportCapabilities {
                peer: peer_id.clone(),
            }
        })?;
        manifest.transport_capabilities_hash = hash;
        // Ensure the manifest mirrors the actual entropy/acceleration configuration even if
        // callers forget to normalise the advertised feature bits when toggling codecs.
        let normalized = self.normalize_viewer_feature_bits(self.capabilities());
        manifest.capabilities = normalized;
        manifest.entropy_tables_checksum = Some(self.bundle_tables_hash);
        Ok(())
    }

    /// Ensure the manifest's advertised transport capabilities hash matches the negotiated value.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError::MissingTransportCapabilities`] if the peer has not
    /// completed negotiation and [`StreamingProcessError::TransportCapabilitiesHashMismatch`]
    /// when the manifest hash differs from the recorded resolution.
    pub fn validate_manifest_transport_capabilities(
        &self,
        peer_id: &PeerId,
        manifest: &ManifestV1,
    ) -> Result<(), StreamingProcessError> {
        self.ensure_manifest_entropy_mode_supported(manifest)?;
        let expected = self.transport_capabilities_hash(peer_id).ok_or_else(|| {
            StreamingProcessError::MissingTransportCapabilities {
                peer: peer_id.clone(),
            }
        })?;
        if manifest.transport_capabilities_hash != expected {
            return Err(StreamingProcessError::TransportCapabilitiesHashMismatch {
                peer: peer_id.clone(),
                expected,
                found: manifest.transport_capabilities_hash,
            });
        }
        self.ensure_manifest_entropy_mode_negotiated(peer_id, manifest)?;
        Ok(())
    }
}

fn snapshot_temp_path(path: &Path) -> PathBuf {
    path.with_added_extension("tmp")
}

fn read_snapshot_bytes(path: &Path) -> Result<Option<Vec<u8>>, StreamingSnapshotError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(StreamingSnapshotError::Io(err)),
    }
}

fn decode_snapshot_bytes(
    bytes: &[u8],
    encryptor: &SymmetricEncryptor<ChaCha20Poly1305>,
) -> Result<StreamingSnapshotFile, StreamingSnapshotError> {
    let plaintext = encryptor.decrypt_easy(SNAPSHOT_AAD, bytes)?;
    let file = decode_snapshot_plaintext(&plaintext)?;
    if file.version != SNAPSHOT_VERSION {
        return Err(StreamingSnapshotError::UnsupportedVersion {
            found: file.version,
        });
    }
    Ok(file)
}

fn promote_snapshot_temp(tmp_path: &Path, main_path: &Path) {
    let promoted = match fs::rename(tmp_path, main_path) {
        Ok(()) => true,
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            if let Err(remove_err) = fs::remove_file(main_path) {
                warn!(
                    ?remove_err,
                    path = %main_path.display(),
                    "failed to remove streaming snapshot before promotion"
                );
                false
            } else if let Err(rename_err) = fs::rename(tmp_path, main_path) {
                warn!(
                    ?rename_err,
                    path = %tmp_path.display(),
                    "failed to promote streaming snapshot temp file after removal"
                );
                false
            } else {
                true
            }
        }
        Err(err) => {
            warn!(
                ?err,
                path = %tmp_path.display(),
                "failed to promote streaming snapshot temp file"
            );
            false
        }
    };

    if promoted {
        if let Some(parent) = main_path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(err) = sync_dir(parent) {
                    warn!(
                        ?err,
                        path = %parent.display(),
                        "failed to sync streaming snapshot directory"
                    );
                }
            }
        }
    }
}

fn decode_snapshot_plaintext(
    plaintext: &[u8],
) -> Result<StreamingSnapshotFile, StreamingSnapshotError> {
    if plaintext.len() < norito_core::Header::SIZE || !plaintext.starts_with(&norito_core::MAGIC) {
        return Err(StreamingSnapshotError::Codec(NoritoError::LengthMismatch));
    }
    let align = norito_core::archived_payload_align::<StreamingSnapshotFile>();
    let aligned = align_slice(plaintext, align, norito_core::Header::SIZE)?;
    norito_core::from_bytes_view(aligned.as_slice())
        .and_then(|view| {
            view.decode_exact_with(norito_core::decode_field_canonical::<StreamingSnapshotFile>)
        })
        .map_err(StreamingSnapshotError::Codec)
}

fn sync_dir(path: &Path) -> io::Result<()> {
    let file = fs::File::open(path)?;
    file.sync_all()
}

/// Abstraction over the transport used to deliver streaming control frames.
pub trait StreamingControlTx: Clone + Send + Sync + 'static {
    /// Send a control frame to the specified peer.
    fn send_control(&self, peer_id: &PeerId, frame: ControlFrame);
}

impl StreamingControlTx for IrohaNetwork {
    fn send_control(&self, peer_id: &PeerId, frame: ControlFrame) {
        self.post(Post {
            data: NetworkMessage::StreamingControl(Box::new(frame)),
            peer_id: peer_id.clone(),
            priority: Priority::High,
        });
    }
}

/// Helper responsible for stamping manifests with negotiated session state and delivering the
/// resulting control frames to viewers.
#[derive(Clone)]
pub struct ManifestPublisher<Tx>
where
    Tx: StreamingControlTx,
{
    streaming: StreamingHandle,
    sender: Tx,
}

impl<Tx> ManifestPublisher<Tx>
where
    Tx: StreamingControlTx,
{
    /// Construct a new manifest publisher using the provided streaming state and control-frame
    /// transport.
    #[must_use]
    pub fn new(streaming: StreamingHandle, sender: Tx) -> Self {
        Self { streaming, sender }
    }

    /// Populate manifest metadata and emit a `ManifestAnnounce` control frame.
    ///
    /// When feedback statistics are available, a `FeedbackHint` frame is emitted immediately after
    /// the manifest so viewers receive the latest parity guidance. If no feedback has been recorded
    /// yet, the publisher still transmits the manifest after stamping the negotiated transport
    /// capabilities and defers feedback until the next window.
    ///
    /// # Errors
    ///
    /// Returns [`StreamingProcessError`] if transport capabilities are missing or the manifest could
    /// not be populated with the negotiated session state.
    pub fn announce(
        &self,
        peer: &Peer,
        manifest: ManifestV1,
        hint: Option<FeedbackHintFrame>,
    ) -> Result<(), StreamingProcessError> {
        let mut manifest = manifest;
        let mut hint = hint.unwrap_or(FeedbackHintFrame {
            stream_id: manifest.stream_id,
            loss_ewma_q16: 0,
            latency_gradient_q16: 0,
            observed_rtt_ms: 0,
            report_interval_ms: 0,
            parity_chunks: 0,
        });

        if hint.stream_id != manifest.stream_id {
            hint.stream_id = manifest.stream_id;
        }

        if let Err(err) = self
            .streaming
            .queue_privacy_route_updates_for_manifest(&manifest)
        {
            match err {
                StreamingProcessError::PrivacyRouteExpired { .. }
                | StreamingProcessError::NoActivePrivacyRoutes { .. } => {}
                other => return Err(other),
            }
        }

        match self
            .streaming
            .populate_manifest(peer.id(), &mut manifest, &mut hint)
        {
            Ok(()) => {
                self.send_manifest(peer, manifest);
                self.send_feedback_hint(peer, hint);
                Ok(())
            }
            Err(StreamingProcessError::MissingFeedbackParity { .. }) => {
                self.streaming
                    .apply_manifest_transport_capabilities(peer.id(), &mut manifest)?;
                self.send_manifest(peer, manifest);
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    fn send_manifest(&self, peer: &Peer, manifest: ManifestV1) {
        self.sender.send_control(
            peer.id(),
            ControlFrame::ManifestAnnounce(Box::new(ManifestAnnounceFrame { manifest })),
        );
    }

    fn send_feedback_hint(&self, peer: &Peer, hint: FeedbackHintFrame) {
        self.sender
            .send_control(peer.id(), ControlFrame::FeedbackHint(hint));
    }
}

impl Default for StreamingHandle {
    fn default() -> Self {
        Self::new()
    }
}

/// Consume streaming-related domain events and update the runtime ticket state accordingly.
pub async fn run_ticket_event_listener(
    streaming: StreamingHandle,
    mut events: broadcast::Receiver<EventBox>,
) {
    loop {
        match events.recv().await {
            Ok(event) => {
                if let Err(err) = process_streaming_event(&streaming, event) {
                    warn!(?err, "failed to process streaming ticket event");
                }
            }
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                warn!(
                    skipped,
                    "dropped {skipped} streaming ticket events due to lag"
                );
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

fn process_streaming_event(
    streaming: &StreamingHandle,
    event: EventBox,
) -> Result<(), StreamingProcessError> {
    match event {
        EventBox::Data(event) => match event.as_ref() {
            DataEvent::Domain(domain) => process_streaming_domain_event(streaming, domain),
            _ => Ok(()),
        },
        _ => Ok(()),
    }
}

fn process_streaming_domain_event(
    streaming: &StreamingHandle,
    domain: &DomainEvent,
) -> Result<(), StreamingProcessError> {
    match domain {
        DomainEvent::StreamingTicketReady(ready) => streaming.apply_ticket_ready(ready),
        DomainEvent::StreamingTicketRevoked(revoked) => streaming.apply_ticket_revoked(revoked),
        _ => Ok(()),
    }
}

/// Snapshot wrapper for transport keys to avoid leaking the internal representation.
#[derive(Clone, Copy, Debug)]
pub struct TransportKeysSnapshot(TransportKeys);

impl TransportKeysSnapshot {
    /// Viewer-side send key (broadcast to publisher).
    #[must_use]
    pub fn send(&self) -> &[u8; 32] {
        &self.0.send
    }

    /// Viewer-side receive key (used to decrypt publisher payloads).
    #[must_use]
    pub fn recv(&self) -> &[u8; 32] {
        &self.0.recv
    }
}

#[cfg(test)]
mod tests;
