//! Data availability ingest handlers for Torii.

#![allow(clippy::redundant_pub_crate)]
#[path = "upload.rs"]
pub(super) mod upload;
use super::custody::StreamWindow;
use super::persistence::ReceiptInsertOutcome;
use super::rs16::{
    MAX_CANONICAL_PAYLOAD_BYTES, MAX_CHUNK_SIZE_BYTES, MAX_DATA_CHUNKS, MAX_DATA_SHARDS,
    MAX_PARITY_SHARDS, MAX_ROW_PARITY_SOURCE_STRIPES, MAX_ROW_PARITY_STRIPES, MIN_CHUNK_SIZE_BYTES,
    build_chunk_commitments, validate_erasure_work_budget,
};
use super::taikai::stream::PaidStream;
use super::work::Standing;
use super::{
    DaIngestAdmissionSnapshot, DaSpoolAction, DaSpoolActionOutput, DaSpoolBatch,
    DaSpoolBatchReport, persistence, storage_class_label, taikai, taikai::taikai_ingest,
};
use crate::{
    SharedAppState,
    blocking_lane::BlockingLane,
    panic_recovery,
    routing::MaybeTelemetry,
    sorafs::api::ResponseError,
    utils::{self, ResponseFormat},
};
use axum::{
    extract::{Extension, Path as AxumPath, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::Response,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use blake3::hash as blake3_hash;
use eyre::{WrapErr, eyre};
use iroha_config::parameters::actual::{DaReplicationPolicy, Nexus as ConfigNexus};
use iroha_core::da::{
    LaneEpoch, ReplayCache, ReplayFingerprint, ReplayInsertOutcome, ReplayKey, ReplayReservation,
};
use iroha_crypto::{
    KeyPair, Signature,
    encryption::{ChaCha20Poly1305, SymmetricEncryptor},
};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    da::{
        commitment::{DaCommitmentRecord, DaProofScheme},
        pin_intent::DaPinIntent,
        prelude::*,
    },
    sorafs::pin_registry::{ManifestDigest, StorageClass},
};
use iroha_logger::{error, warn};
use iroha_model_base::topology::LaneId;
use iroha_torii_shared::da::sampling::compute_sample_window;
#[cfg(test)]
use norito::json::Map;
use norito::{
    json::{self, JsonSerialize},
    to_bytes,
};
use sorafs_car::da_payload::chunk_profile_for_request;
use sorafs_car::{
    ChunkStore, build_plan_from_da_manifest, fetch_plan::try_chunk_fetch_plan_to_json,
};
use sorafs_manifest::pdp::PdpCommitmentV1;
use std::{
    borrow::{Cow, ToOwned},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
const HEADER_SORA_PDP_COMMITMENT: &str = "sora-pdp-commitment";
const META_DA_REGISTRY_OWNER: &str = "da.registry.owner";
const RETIRED_TAIKAI_CACHE_HINT_KEY: &str = "taikai.cache_hint";
const BYTES_PER_GIB: u64 = 1024 * 1024 * 1024;
const SECS_PER_MONTH: u64 = 30 * 24 * 60 * 60;
/// How far a publisher's clock may run ahead of this node's.
const ISSUE_TIME_SKEW_SECS: u64 = 5 * 60;
struct FreshReplayReservation {
    cache: Arc<ReplayCache>,
    reservation: Option<ReplayReservation>,
    committed: bool,
}
impl FreshReplayReservation {
    fn new(cache: Arc<ReplayCache>, reservation: ReplayReservation) -> Self {
        Self {
            cache,
            reservation: Some(reservation),
            committed: false,
        }
    }
    fn commit(&mut self) {
        if let Some(reservation) = self.reservation.take() {
            let _ = self.cache.commit_reservation(&reservation);
        }
        self.committed = true;
    }
    fn resolve_receipt_outcome(&mut self, outcome: &ReceiptInsertOutcome) {
        if matches!(
            outcome,
            ReceiptInsertOutcome::Stored { .. } | ReceiptInsertOutcome::Duplicate { .. }
        ) {
            self.commit();
        }
    }
}
impl Drop for FreshReplayReservation {
    fn drop(&mut self) {
        if !self.committed
            && let Some(reservation) = self.reservation.take()
        {
            let _ = self.cache.rollback_reservation(reservation);
        }
    }
}
#[cfg(test)]
mod fresh_replay_reservation_tests {
    use super::*;
    use crate::da::DaSpooler;
    use iroha_core::da::ReplayCacheConfig;

    #[test]
    fn reservation_rolls_back_uncommitted_entries_and_retains_committed_entries() {
        let cache = Arc::new(ReplayCache::new(ReplayCacheConfig::new()));
        let key = ReplayKey::new(
            LaneEpoch::new(LaneId::SINGLE, 19),
            0,
            ReplayFingerprint::from_hash(blake3_hash(b"taikai-replay-reservation")),
        );
        let now = Instant::now();
        let (first_outcome, first_reservation) = cache.reserve(key, now);
        assert!(matches!(first_outcome, ReplayInsertOutcome::Fresh { .. }));
        let first_reservation = first_reservation.expect("fresh outcome carries reservation");
        {
            let _reservation = FreshReplayReservation::new(Arc::clone(&cache), first_reservation);
        }
        let (second_outcome, second_reservation) = cache.reserve(key, now);
        assert!(matches!(second_outcome, ReplayInsertOutcome::Fresh { .. }));
        let second_reservation = second_reservation.expect("fresh outcome carries reservation");
        {
            let mut reservation =
                FreshReplayReservation::new(Arc::clone(&cache), second_reservation);
            reservation.commit();
        }
        assert!(matches!(
            cache.insert(key, now),
            ReplayInsertOutcome::Duplicate { .. }
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn queued_reservation_survives_submitter_cancellation() {
        let cache = Arc::new(ReplayCache::new(ReplayCacheConfig::new()));
        let key = ReplayKey::new(
            LaneEpoch::new(LaneId::SINGLE, 20),
            0,
            ReplayFingerprint::from_hash(blake3_hash(b"taikai-cancelled-submitter")),
        );
        let now = Instant::now();
        let (outcome, reservation) = cache.reserve(key, now);
        assert!(matches!(outcome, ReplayInsertOutcome::Fresh { .. }));
        let mut replay_reservation = FreshReplayReservation::new(
            Arc::clone(&cache),
            reservation.expect("fresh outcome carries reservation"),
        );

        let release = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let release_for_action = Arc::clone(&release);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
        let mut batch = DaSpoolBatch::new();
        batch.push(DaSpoolAction::new("blocked_artifact", move || {
            let _ = started_tx.send(());
            let (lock, wake) = &*release_for_action;
            let mut released = lock.lock().expect("release lock");
            while !*released {
                released = wake.wait(released).expect("release wait");
            }
            Ok(DaSpoolActionOutput::None)
        }));
        batch.push_commit(DaSpoolAction::new("receipt_log", move || {
            let outcome = ReceiptInsertOutcome::Stored {
                cursor_advanced: true,
            };
            replay_reservation.resolve_receipt_outcome(&outcome);
            let _ = finished_tx.send(());
            Ok(DaSpoolActionOutput::ReceiptOutcome(outcome))
        }));
        let spooler = DaSpooler::spawn(
            std::num::NonZeroUsize::new(1).expect("non-zero queue"),
            std::num::NonZeroUsize::new(1).expect("non-zero batch"),
            MaybeTelemetry::disabled(),
        );
        let submitter = Arc::clone(&spooler);
        let submit = tokio::spawn(async move { submitter.submit(batch).await });
        started_rx.await.expect("worker started artifact action");

        submit.abort();
        assert!(
            submit
                .await
                .expect_err("submitter must be cancelled")
                .is_cancelled()
        );
        assert!(matches!(
            cache.insert(key, now),
            ReplayInsertOutcome::InFlight { .. }
        ));

        let (lock, wake) = &*release;
        *lock.lock().expect("release lock") = true;
        wake.notify_all();
        tokio::time::timeout(crate::test_utils::HANG_LIMIT, finished_rx)
            .await
            .expect("worker must finish after release")
            .expect("commit action must signal completion");
        assert!(matches!(
            cache.insert(key, now),
            ReplayInsertOutcome::Duplicate { .. }
        ));
    }
}
#[derive(Debug)]
struct CanonicalPayload<'a> {
    bytes: Cow<'a, [u8]>,
}
impl CanonicalPayload<'_> {
    fn as_slice(&self) -> &[u8] {
        &self.bytes
    }
    fn into_vec(self) -> Vec<u8> {
        self.bytes.into_owned()
    }
}
async fn run_da_ingest_compute_job<T, F>(
    limiter: super::DaWorkLimit,
    account: &AccountId,
    standing: Standing,
    job: F,
) -> Result<T, (StatusCode, String)>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, (StatusCode, String)> + Send + 'static,
{
    let permit = limiter.acquire(account, standing).await?;
    panic_recovery::join_recoverable(panic_recovery::spawn_blocking_recoverable(move || {
        let result = job();
        // The owned permit lives in the physical worker. Dropping the request
        // future only detaches this task; capacity is not released until the
        // blocking computation has actually stopped.
        drop(permit);
        result
    }))
    .await
    .map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("DA ingest compute worker failed: {err}"),
        )
    })?
}
struct DaManifestComputeArtifacts {
    server_assignment: persistence::DaIngestServerAssignmentV1,
    proof_scheme: DaProofScheme,
    canonical_payload: Vec<u8>,
    chunk_store: ChunkStore,
    manifest: ManifestArtifacts,
    enforced_retention: RetentionPolicy,
    retention_mismatch: bool,
    taikai_ssm_payload: Option<Vec<u8>>,
    taikai_trm_payload: Option<Vec<u8>>,
    verified_media: Option<VerifiedMedia>,
    queued_at_secs: u64,
}

struct VerifiedMedia {
    envelope: taikai_ingest::EnvelopeArtifacts,
    signing: taikai::TaikaiSsmOutcome,
    routing: Option<iroha_data_model::taikai::TaikaiRoutingManifestV1>,
}

impl DaManifestComputeArtifacts {
    /// Perform all media checks before reserving a durable replay identity. A
    /// malformed signature or an incomplete window must be correctable in place.
    fn verify_media(
        mut self,
        request: &DaIngestRequest,
        paid: Option<PaidStream>,
        spool: &Path,
        observer: &dyn Fn(Duration),
    ) -> Result<Self, (StatusCode, String)> {
        let Some(paid) = paid else { return Ok(self) };
        let envelope = taikai_ingest::build_envelope(
            &self.manifest,
            &self.chunk_store,
            &self.canonical_payload,
            Some(observer),
        )?;
        let ssm = self.taikai_ssm_payload.as_deref().ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "metadata entry `taikai.ssm` is required for Taikai segments".to_owned(),
            )
        })?;
        if request.norito_manifest.as_deref() != Some(self.manifest.encoded.as_slice()) {
            return Err((
                StatusCode::BAD_REQUEST,
                "Taikai requires the exact canonical manifest".into(),
            ));
        }
        let signing = taikai::validate_taikai_ssm(
            ssm,
            (&self.manifest.manifest_hash, &envelope.car_digest),
            &envelope.envelope_bytes,
            envelope.telemetry.segment_sequence,
        )?;
        taikai::validate_taikai_publisher_owner(&signing, &request.owner)?;
        if signing.alias_binding != paid.binding.alias_binding() {
            return Err((
                StatusCode::FORBIDDEN,
                "SSM does not identify the paid stream transaction".into(),
            ));
        }
        let routing = self
            .taikai_trm_payload
            .as_deref()
            .map(|trm| taikai::validate_taikai_trm(trm, &envelope, &signing.alias_binding))
            .transpose()?;
        taikai_ingest::require_open_segment(
            spool,
            LaneEpoch::new(request.lane_id, request.epoch),
            &signing.alias_binding,
            envelope.envelope.segment_sequence,
        )?;
        if let Some(trm) = &routing {
            taikai::window::validate_window(spool, trm, &envelope.envelope)
        } else {
            taikai::window::validate_segment(spool, &signing.alias_binding, &envelope.envelope)
        }
        .map_err(|error| {
            let code = match error.kind() {
                ErrorKind::NotFound | ErrorKind::AlreadyExists => StatusCode::CONFLICT,
                ErrorKind::InvalidData | ErrorKind::InvalidInput => StatusCode::BAD_REQUEST,
                _ => StatusCode::SERVICE_UNAVAILABLE,
            };
            (code, format!("invalid Taikai media coverage: {error}"))
        })?;
        self.verified_media = Some(VerifiedMedia {
            envelope,
            signing,
            routing,
        });
        Ok(self)
    }
}

struct DaManifestPreparedRequest {
    canonical_payload: Vec<u8>,
    chunk_store: ChunkStore,
}

fn admission_snapshot_for_request(
    app: &crate::AppState,
    owner: &AccountId,
    lane_id: LaneId,
    epoch: u64,
) -> Result<DaIngestAdmissionSnapshot, (StatusCode, String)> {
    let snapshot = super::committed_da_ingest_admission_snapshot(&app.state).map_err(|error| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("committed DA ingest admission policy is invalid: {error}"),
        )
    })?;
    if !snapshot.is_configured() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "DA ingest is disabled until governance installs an admission policy".to_owned(),
        ));
    }
    if !snapshot.authorizes(owner, lane_id, epoch) {
        return Err((
            StatusCode::FORBIDDEN,
            "authenticated account is not an authorised producer for this active DA lane/epoch"
                .to_owned(),
        ));
    }
    Ok(snapshot)
}

/// The writer can adopt a different randomized signature for this same signed identity.
/// Keep the exact selected intent for receipt retirement and for the eventual queue offer.
fn queue_da_receipt_pin(
    batch: &mut DaSpoolBatch,
    spool_dir: PathBuf,
    record: &DaCommitmentRecord,
    digest: BlobDigest,
    fingerprint: ReplayFingerprint,
    candidate: persistence::VerifiedPinIntent,
) -> Arc<OnceLock<persistence::VerifiedPinIntent>> {
    let selected = Arc::new(OnceLock::new());
    let output = Arc::clone(&selected);
    let (lane, epoch, sequence, ticket) = (
        record.lane_id,
        record.epoch,
        record.sequence,
        record.storage_ticket,
    );
    batch.push(DaSpoolAction::new("pin_intent", move || {
        let stored = persistence::write_da_pin_intent(
            &spool_dir,
            &candidate,
            &digest,
            lane,
            epoch,
            sequence,
            &ticket,
            &fingerprint,
        )
        .map_err(|error| error.to_string())?;
        // An empty spool path leaves the verified in-memory candidate unchanged.
        output
            .set(stored.map_or(candidate, |(_, intent)| intent))
            .map_err(|_| "DA pin writer published its selection twice".to_owned())?;
        Ok(DaSpoolActionOutput::None)
    }));
    selected
}

/// Receipt state fenced by the replay lifecycle lock for the entire commit attempt.
struct DaReceiptCommit<'a> {
    log: &'a super::DaReceiptLog,
    replay: &'a mut FreshReplayReservation,
    spool_dir: &'a Path,
    selected: Option<&'a persistence::VerifiedPinIntent>,
}

impl DaReceiptCommit<'_> {
    /// An append can publish a receipt before a cursor write fails. Adopt that exact receipt
    /// first, so an authorized retry finds it and retirement sees the complete replay window.
    fn recover_append_error(
        &mut self,
        key: ReplayKey,
        owner: &AccountId,
        snapshot: impl FnOnce() -> Result<Option<DaIngestAdmissionSnapshot>, String>,
        committed: impl FnOnce(&StorageTicketId) -> Option<DaPinIntent>,
        append_error: String,
    ) -> String {
        match self
            .log
            .receipt_for_duplicate(key.lane_epoch, key.sequence, key.fingerprint)
        {
            Ok(Some(_)) => self.replay.commit(),
            Ok(None) => {}
            Err(error) => {
                return format!(
                    "{append_error}; failed to reconcile a possibly published DA receipt: {error}"
                );
            }
        }
        let snapshot = match snapshot() {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => return append_error,
            Err(error) => {
                return format!(
                    "{append_error}; could not reconcile DA receipt because the committed DA admission policy is invalid: {error}"
                );
            }
        };
        if !snapshot.authorizes(owner, key.lane_epoch.lane_id, key.lane_epoch.epoch) {
            return self.retire(&snapshot, committed, append_error);
        }
        append_error
    }

    /// Reconcile receipts, cursors and cache before releasing any pin, including after an
    /// uncertain append. An absent policy supplies no authority to purge replay evidence.
    fn retire(
        &self,
        snapshot: &DaIngestAdmissionSnapshot,
        committed: impl FnOnce(&StorageTicketId) -> Option<DaPinIntent>,
        reason: String,
    ) -> String {
        if snapshot.is_configured()
            && let Err(error) = reconcile_da_replay_state(snapshot, self.log, &self.replay.cache)
        {
            return format!("{reason}; {error}");
        }
        retired_da_receipt_error(snapshot, self.spool_dir, self.selected, committed, reason)
    }
}

/// A previously admitted producer can lose authority temporarily when the catalog changes.
/// Only an advanced policy epoch that no longer authorizes the producer is irreversible.
/// Each change advances the floor, and only the preceding current epoch can become grace.
/// Keep a pin already indexed by the committed World. Compare and unlink the exact local
/// intent after dropping the State view, preserving the original rejection on any failure.
fn retired_da_receipt_error(
    snapshot: &DaIngestAdmissionSnapshot,
    spool_dir: &Path,
    selected: Option<&persistence::VerifiedPinIntent>,
    committed: impl FnOnce(&StorageTicketId) -> Option<DaPinIntent>,
    reason: String,
) -> String {
    let Some(intent) = selected.map(persistence::VerifiedPinIntent::intent) else {
        return reason;
    };
    let retired = snapshot
        .policy
        .as_ref()
        .and_then(|policy| policy.lane(intent.lane_id))
        .is_some_and(|lane| {
            intent.epoch < lane.current_epoch
                && !lane.authorizes(&intent.authorization.owner, intent.epoch)
        });
    if !retired
        || spool_dir.as_os_str().is_empty()
        || committed(&intent.storage_ticket).as_ref() == Some(intent)
    {
        return reason;
    }
    match persistence::release_da_pin_intent(spool_dir, intent) {
        Ok(()) => reason,
        Err(error) => format!("{reason}; failed to release retired DA pin intent: {error}"),
    }
}

fn reconcile_da_replay_state(
    snapshot: &DaIngestAdmissionSnapshot,
    receipt_log: &super::DaReceiptLog,
    replay_cache: &ReplayCache,
) -> Result<(), String> {
    let retired = receipt_log
        .retain_lane_epochs(|lane_epoch| snapshot.retains(lane_epoch.lane_id, lane_epoch.epoch))
        .map_err(|error| format!("failed to retire superseded DA replay windows: {error}"))?;
    for lane_epoch in retired {
        replay_cache.clear_lane_epoch(lane_epoch);
    }
    Ok(())
}

/// Transformed metadata and optional Taikai SSM/TRM payloads retained for assignment.
type ServerAssignedMetadata = (ExtraMetadata, Option<Vec<u8>>, Option<Vec<u8>>);

fn metadata_for_server_assignment(
    request: &DaIngestRequest,
    transformed_metadata: &ExtraMetadata,
    enforced_retention: &RetentionPolicy,
) -> Result<ServerAssignedMetadata, (StatusCode, String)> {
    let mut metadata = transformed_metadata.clone();
    let taikai_ssm_payload = taikai_ingest::take_ssm_entry(&mut metadata)?;
    if matches!(request.blob_class, BlobClass::TaikaiSegment)
        && taikai_ssm_payload.is_some()
        && request.norito_manifest.is_none()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "Taikai ingest requests carrying `taikai.ssm` require a caller-supplied `norito_manifest`"
                .to_owned(),
        ));
    }
    let taikai_trm_payload = taikai_ingest::take_trm_entry(&mut metadata)?;
    let taikai_availability = if matches!(request.blob_class, BlobClass::TaikaiSegment) {
        taikai::taikai_availability_from_metadata(&request.metadata, taikai_trm_payload.as_deref())?
    } else {
        None
    };
    if matches!(request.blob_class, BlobClass::TaikaiSegment) {
        taikai::apply_taikai_ingest_tags(
            &mut metadata,
            taikai_availability,
            enforced_retention,
            request.total_size,
        );
    }
    Ok((metadata, taikai_ssm_payload, taikai_trm_payload))
}

fn validate_assigned_transformed_metadata(
    request: &DaIngestRequest,
    assigned: &ExtraMetadata,
) -> Result<(), (StatusCode, String)> {
    if request.metadata.items.len() != assigned.items.len() {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "durable DA ingest assignment metadata count does not match the signed request"
                .to_owned(),
        ));
    }
    for (submitted, stored) in request.metadata.items.iter().zip(&assigned.items) {
        if submitted.key != stored.key || submitted.visibility != stored.visibility {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "durable DA ingest assignment metadata identity does not match the signed request"
                    .to_owned(),
            ));
        }
        match submitted.visibility {
            MetadataVisibility::Public => {
                if submitted != stored {
                    return Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!(
                            "durable DA ingest assignment changed public metadata entry `{}`",
                            submitted.key
                        ),
                    ));
                }
            }
            MetadataVisibility::GovernanceOnly => match &submitted.encryption {
                MetadataEncryption::ChaCha20Poly1305(_) => {
                    if submitted != stored {
                        return Err((
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!(
                                "durable DA ingest assignment changed caller-encrypted metadata entry `{}`",
                                submitted.key
                            ),
                        ));
                    }
                }
                MetadataEncryption::None => {
                    if !matches!(stored.encryption, MetadataEncryption::ChaCha20Poly1305(_)) {
                        return Err((
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!(
                                "durable DA ingest assignment did not encrypt metadata entry `{}`",
                                submitted.key
                            ),
                        ));
                    }
                }
            },
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn recover_da_manifest_artifacts(
    request: &DaIngestRequest,
    canonical_payload: &[u8],
    chunk_store: &ChunkStore,
    assignment: &persistence::DaIngestServerAssignmentV1,
    chunking_observer: Option<&dyn Fn(Duration)>,
) -> Result<DaManifestComputeArtifacts, (StatusCode, String)> {
    if assignment.queued_at_secs == 0
        || assignment.retention_mismatch
            != (assignment.enforced_retention != request.retention_policy)
    {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "durable DA ingest assignment contains inconsistent server policy fields".to_owned(),
        ));
    }
    validate_assigned_transformed_metadata(request, &assignment.transformed_metadata)?;
    let (metadata, taikai_ssm_payload, taikai_trm_payload) = metadata_for_server_assignment(
        request,
        &assignment.transformed_metadata,
        &assignment.enforced_retention,
    )?;
    let manifest = DaManifestV1::decode_canonical(&assignment.manifest_bytes).map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to decode durable assigned DA manifest: {err}"),
        )
    })?;
    let canonical_manifest = to_bytes(&manifest).map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to re-encode durable assigned DA manifest: {err}"),
        )
    })?;
    if canonical_manifest != assignment.manifest_bytes {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "durable assigned DA manifest is not canonically encoded".to_owned(),
        ));
    }
    let blob_hash = BlobDigest::from_hash(*chunk_store.payload_digest());
    let chunk_root = BlobDigest::new(*chunk_store.por_tree().root());
    let (total_stripes, shards_per_stripe) =
        manifest_stripe_layout_fields(chunk_store.chunks().len(), &request.erasure_profile)?;
    let chunking_started = Instant::now();
    let chunk_commitments = build_chunk_commitments(request, chunk_store, canonical_payload)?;
    if let Some(observer) = chunking_observer {
        observer(chunking_started.elapsed());
    }
    verify_manifest_against_request(
        request,
        &manifest,
        &assignment.enforced_retention,
        &metadata,
        &chunk_commitments,
        blob_hash,
        chunk_root,
        &manifest.rent_quote,
    )
    .map_err(|(_, message)| (StatusCode::INTERNAL_SERVER_ERROR, message))?;
    if manifest.total_stripes != total_stripes
        || manifest.shards_per_stripe != shards_per_stripe
        || manifest.ipa_commitment != ipa_commitment_from_chunks(&chunk_commitments)?
    {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "durable assigned DA manifest has inconsistent stripe or IPA commitment fields"
                .to_owned(),
        ));
    }
    let expected_issued_at = if matches!(request.blob_class, BlobClass::TaikaiSegment) {
        request
            .norito_manifest
            .as_deref()
            .map(DaManifestV1::decode_canonical)
            .transpose()
            .map_err(|err| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("failed to recheck submitted Taikai manifest: {err}"),
                )
            })?
            .map_or(assignment.queued_at_secs, |manifest| {
                manifest.issued_at_unix
            })
    } else {
        assignment.queued_at_secs
    };
    if manifest.issued_at_unix != expected_issued_at {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "durable assigned DA manifest has an inconsistent issuance time".to_owned(),
        ));
    }
    let mut fingerprint_template = manifest.clone();
    fingerprint_template.storage_ticket = StorageTicketId::default();
    fingerprint_template.issued_at_unix = 0;
    let fingerprint = manifest_fingerprint(&fingerprint_template)?;
    if manifest.storage_ticket.as_bytes() != fingerprint.as_bytes() {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "durable assigned DA manifest storage ticket is not its canonical fingerprint"
                .to_owned(),
        ));
    }
    let (rent_gib, rent_months) =
        rent_usage_from_request(request.total_size, &assignment.enforced_retention)?;
    let manifest_hash = BlobDigest::from_hash(blake3_hash(&assignment.manifest_bytes));
    Ok(DaManifestComputeArtifacts {
        verified_media: None,
        server_assignment: assignment.clone(),
        proof_scheme: assignment.proof_scheme,
        canonical_payload: canonical_payload.to_vec(),
        chunk_store: chunk_store.clone(),
        manifest: ManifestArtifacts {
            storage_ticket: manifest.storage_ticket,
            manifest,
            encoded: assignment.manifest_bytes.clone(),
            manifest_hash,
            blob_hash,
            chunk_root,
            fingerprint,
            rent_gib,
            rent_months,
        },
        enforced_retention: assignment.enforced_retention.clone(),
        retention_mismatch: assignment.retention_mismatch,
        taikai_ssm_payload,
        taikai_trm_payload,
        queued_at_secs: assignment.queued_at_secs,
    })
}

/// Normalise the payload and build the chunk store of a request whose witnesses
/// [`authenticate_da_ingest_request`] verified (`_witnesses`); the signatures are not verified
/// again.
fn prepare_da_manifest_request(
    request: &DaIngestRequest,
    _witnesses: &DaIngestWitnessesVerified,
) -> Result<DaManifestPreparedRequest, (StatusCode, String)> {
    let canonical = normalize_payload(request)?;
    validate_request(request, canonical.as_slice())
        .map_err(|(status, message)| (status, message.to_owned()))?;
    if request
        .metadata
        .items
        .iter()
        .any(|entry| entry.key == RETIRED_TAIKAI_CACHE_HINT_KEY)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "retired Taikai metadata field `taikai.cache_hint` is not accepted in V1".to_owned(),
        ));
    }
    let chunk_store = try_build_chunk_store(request, canonical.as_slice())?;
    Ok(DaManifestPreparedRequest {
        canonical_payload: canonical.into_vec(),
        chunk_store,
    })
}

/// How far the clock of a publisher may run ahead of this node.
const ISSUANCE_CLOCK_SKEW_SECS: u64 = 300;

/// Retention covers the later of admission and issuance. A caller therefore
/// must not choose an issuance time that keeps its media for longer.
fn require_current_issuance(issued: u64, now: u64) -> Result<(), (StatusCode, String)> {
    let ahead = issued.saturating_sub(now);
    if ahead > ISSUANCE_CLOCK_SKEW_SECS {
        return Err((
            StatusCode::TOO_EARLY,
            format!(
                "the DA manifest was issued {ahead} s in the future; correct the clock of the publisher"
            ),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn compute_da_manifest_candidate(
    request: &DaIngestRequest,
    prepared: DaManifestPreparedRequest,
    nexus: &ConfigNexus,
    committed_height: u64,
    governance_metadata_key: Option<&[u8; 32]>,
    governance_metadata_key_label: Option<&str>,
    replication_policy: &DaReplicationPolicy,
    rent_policy: &DaRentPolicyV1,
    server_assignment_signer: &KeyPair,
    chunking_observer: Option<&dyn Fn(Duration)>,
) -> Result<DaManifestComputeArtifacts, (StatusCode, String)> {
    let DaManifestPreparedRequest {
        canonical_payload,
        chunk_store,
    } = prepared;
    let proof_scheme = lane_proof_scheme(nexus, request.lane_id, committed_height)?;
    let transformed_metadata = encrypt_governance_metadata(
        &request.metadata,
        governance_metadata_key,
        governance_metadata_key_label,
    )?;
    let mut metadata = transformed_metadata.clone();
    let taikai_ssm_payload = taikai_ingest::take_ssm_entry(&mut metadata)?;
    if matches!(request.blob_class, BlobClass::TaikaiSegment)
        && taikai_ssm_payload.is_some()
        && request.norito_manifest.is_none()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "Taikai ingest requests carrying `taikai.ssm` require a caller-supplied `norito_manifest`"
                .to_owned(),
        ));
    }
    let taikai_trm_payload = taikai_ingest::take_trm_entry(&mut metadata)?;
    let taikai_availability = if matches!(request.blob_class, BlobClass::TaikaiSegment) {
        taikai::taikai_availability_from_metadata(&request.metadata, taikai_trm_payload.as_deref())?
    } else {
        None
    };
    let (expected_retention, retention_mismatch) = replication_policy.enforce(
        request.blob_class,
        taikai_availability,
        &request.retention_policy,
    );
    let enforced_retention = expected_retention.clone();
    if matches!(request.blob_class, BlobClass::TaikaiSegment) {
        taikai::apply_taikai_ingest_tags(
            &mut metadata,
            taikai_availability,
            &enforced_retention,
            request.total_size,
        );
    }
    let queued_at_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    let manifest = resolve_manifest_with_observer(
        request,
        &chunk_store,
        canonical_payload.as_slice(),
        &metadata,
        &enforced_retention,
        queued_at_secs,
        rent_policy,
        chunking_observer,
    )?;
    require_current_issuance(manifest.manifest.issued_at_unix, queued_at_secs)?;
    let candidate = persistence::DaIngestServerAssignmentV1::try_new(
        request,
        queued_at_secs,
        transformed_metadata,
        proof_scheme,
        (enforced_retention.clone(), retention_mismatch),
        manifest.encoded.clone(),
        server_assignment_signer,
    )
    .map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to attest DA ingest server assignment: {err}"),
        )
    })?;
    Ok(DaManifestComputeArtifacts {
        verified_media: None,
        server_assignment: candidate,
        proof_scheme,
        canonical_payload,
        chunk_store,
        manifest,
        enforced_retention,
        retention_mismatch,
        taikai_ssm_payload,
        taikai_trm_payload,
        queued_at_secs,
    })
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn compute_da_manifest_artifacts(
    request: &DaIngestRequest,
    nexus: &ConfigNexus,
    committed_height: u64,
    governance_metadata_key: Option<&[u8; 32]>,
    governance_metadata_key_label: Option<&str>,
    replication_policy: &DaReplicationPolicy,
    rent_policy: &DaRentPolicyV1,
    spool_dir: &Path,
    server_assignment_signer: &KeyPair,
    chunking_observer: Option<&dyn Fn(Duration)>,
) -> Result<DaManifestComputeArtifacts, (StatusCode, String)> {
    // The handler authenticates first; this test entry point verifies the same witnesses.
    let witnesses = verify_da_ingest_witnesses(request)
        .map_err(|(status, message)| (status, message.to_owned()))?;
    let prepared = prepare_da_manifest_request(request, &witnesses)?;
    if let Some(assignment) = persistence::load_da_ingest_server_assignment(
        spool_dir,
        request,
        server_assignment_signer.public_key(),
    )
    .map_err(|err| {
        (
            if err.kind() == ErrorKind::AlreadyExists {
                StatusCode::CONFLICT
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            },
            format!("failed to recover durable DA ingest server assignment: {err}"),
        )
    })? {
        return recover_da_manifest_artifacts(
            request,
            prepared.canonical_payload.as_slice(),
            &prepared.chunk_store,
            &assignment,
            chunking_observer,
        );
    }
    compute_da_manifest_candidate(
        request,
        prepared,
        nexus,
        committed_height,
        governance_metadata_key,
        governance_metadata_key_label,
        replication_policy,
        rent_policy,
        server_assignment_signer,
        chunking_observer,
    )
}

fn revalidate_da_ingest_lifecycle(
    paid: Option<PaidStream>,
    app: &crate::AppState,
    authenticated_owner: &AccountId,
    request: &DaIngestRequest,
    format: ResponseFormat,
) -> Result<(), ResponseError> {
    if let Some(paid) = paid {
        if !paid.is_current(&app.state) {
            return Err(ResponseError::from(build_error_response(
                StatusCode::FORBIDDEN,
                "Taikai stream transaction is no longer committed",
                format,
            )));
        }
        let window = LaneEpoch::new(request.lane_id, request.epoch);
        return StreamWindow::new(app, paid, window, request.sequence)
            .require_open(finalized_source_time(&app.state))
            .map_err(|(status, message)| {
                ResponseError::from(build_error_response(status, &message, format))
            });
    }
    let admission_snapshot =
        admission_snapshot_for_request(app, authenticated_owner, request.lane_id, request.epoch)
            .map_err(|(status, message)| {
                ResponseError::from(build_error_response(status, &message, format))
            })?;
    reconcile_da_replay_state(
        &admission_snapshot,
        app.da_receipt_log.as_ref(),
        app.da_replay_cache.as_ref(),
    )
    .map_err(|message| {
        ResponseError::from(build_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            &message,
            format,
        ))
    })
}

fn load_da_ingest_server_assignment_for_handler(
    app: &crate::AppState,
    request: &DaIngestRequest,
    format: ResponseFormat,
) -> Result<Option<persistence::DaIngestServerAssignmentV1>, ResponseError> {
    persistence::load_da_ingest_server_assignment(
        &app.da_ingest.manifest_store_dir,
        request,
        app.da_receipt_signer.public_key(),
    )
    .and_then(|assignment| match assignment {
        Some(assignment) if request.blob_class == BlobClass::TaikaiSegment => keep_live_assignment(
            &app.da_ingest.manifest_store_dir,
            request,
            assignment,
            finalized_source_time(&app.state),
        ),
        other => Ok(other),
    })
    .map_err(|err| {
        let status = match err.kind() {
            ErrorKind::AlreadyExists => StatusCode::CONFLICT,
            ErrorKind::WouldBlock => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ResponseError::from(build_error_response(
            status,
            &format!("failed to select durable DA ingest server assignment: {err}"),
            format,
        ))
    })
}

/// Forget the assignment of a paid request that expired before it got a receipt.
///
/// It has consumed nothing. The same signed request can come back after a long pause and
/// must then get a new deadline. The caller holds the replay lifecycle lock.
pub(super) fn keep_live_assignment(
    spool: &Path,
    request: &DaIngestRequest,
    assignment: persistence::DaIngestServerAssignmentV1,
    finalized: u64,
) -> std::io::Result<Option<persistence::DaIngestServerAssignmentV1>> {
    use super::source::Kept;
    let manifest = DaManifestV1::decode_canonical(&assignment.manifest_bytes)
        .map_err(std::io::Error::other)?;
    let window = LaneEpoch::new(request.lane_id, request.epoch);
    let ticket = manifest.storage_ticket;
    match super::source::kept(spool, &manifest, assignment.queued_at_secs, finalized)? {
        Kept::Live => Ok(Some(assignment)),
        _ if persistence::has_receipt(spool, window, request.sequence, &ticket)? => {
            Ok(Some(assignment))
        }
        Kept::Leaving => Err(std::io::Error::new(
            ErrorKind::WouldBlock,
            "an expired request at this DA sequence is being removed; retry later",
        )),
        Kept::Nothing => {
            persistence::remove_reclaimed_fragment(
                spool,
                Some(&request.network_id),
                window,
                request.sequence,
                &ticket,
            )?;
            Ok(None)
        }
    }
}

fn da_ingest_assignment_replay_identity(
    assignment: &persistence::DaIngestServerAssignmentV1,
    format: ResponseFormat,
) -> Result<(StorageTicketId, ReplayFingerprint), ResponseError> {
    let manifest = DaManifestV1::decode_canonical(&assignment.manifest_bytes).map_err(|err| {
        ResponseError::from(build_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("failed to decode selected DA ingest assignment manifest: {err}"),
            format,
        ))
    })?;
    let fingerprint = ReplayFingerprint::from(*manifest.storage_ticket.as_bytes());
    Ok((manifest.storage_ticket, fingerprint))
}

fn adopt_recovered_da_receipt_in_replay_cache(
    replay_cache: &ReplayCache,
    lane_epoch: LaneEpoch,
    sequence: u64,
    fingerprint: ReplayFingerprint,
) -> Result<(), String> {
    let replay_key = ReplayKey::new(lane_epoch, sequence, fingerprint);
    let (outcome, reservation) = replay_cache.reserve(replay_key, Instant::now());
    match outcome {
        ReplayInsertOutcome::Fresh { .. } => {
            let reservation = reservation
                .ok_or_else(|| "fresh recovered DA receipt has no replay reservation".to_owned())?;
            if !replay_cache.commit_reservation(&reservation) {
                return Err(
                    "fresh recovered DA receipt reservation could not be committed".to_owned(),
                );
            }
            Ok(())
        }
        ReplayInsertOutcome::Duplicate { .. } | ReplayInsertOutcome::StaleSequence { .. } => Ok(()),
        ReplayInsertOutcome::SequenceGap { .. }
            if replay_cache.len_for_lane_epoch(lane_epoch) == 0 =>
        {
            replay_cache
                .prime_lane_epoch(lane_epoch, sequence)
                .map_err(|err| format!("failed to prime recovered DA replay floor: {err}"))
        }
        ReplayInsertOutcome::SequenceGap { .. } => {
            Err("recovered DA receipt would skip live replay entries or reservations".to_owned())
        }
        ReplayInsertOutcome::ConflictingFingerprint { .. } => {
            Err("recovered DA receipt conflicts with the replay-cache fingerprint".to_owned())
        }
        ReplayInsertOutcome::InFlight { .. } => {
            Err("recovered DA receipt still has an in-flight replay reservation".to_owned())
        }
        ReplayInsertOutcome::LaneEpochCapacityExceeded { capacity } => Err(format!(
            "recovered DA receipt exceeds replay lane/epoch capacity {capacity}"
        )),
        ReplayInsertOutcome::ReservationCapacityExceeded { capacity } => Err(format!(
            "recovered DA receipt exceeds replay reservation capacity {capacity}"
        )),
    }
}

enum DaAssignmentReplay {
    Completed(StorageTicketId, ReplayFingerprint),
    Reserved(
        persistence::DaIngestServerAssignmentV1,
        ReplayFingerprint,
        ReplayInsertOutcome,
        Option<FreshReplayReservation>,
    ),
}

fn persist_exact_assignment(
    spool: &Path,
    request: &DaIngestRequest,
    operator: &iroha_crypto::PublicKey,
    assignment: &persistence::DaIngestServerAssignmentV1,
) -> std::io::Result<()> {
    let selected = persistence::load_or_create_da_ingest_server_assignment(
        spool, request, operator, assignment,
    )?;
    if &selected != assignment {
        return Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "durable DA ingest assignment changed after replay reservation",
        ));
    }
    Ok(())
}

/// Reserve the replay identity while the caller owns the lifecycle fence.
/// Paid media freezes its assignment under the source quota lock once capacity
/// is available. Its signed manifest already fixes the ticket and fingerprint.
fn reserve_da_assignment(
    app: &crate::AppState,
    request: &DaIngestRequest,
    lane_epoch: LaneEpoch,
    assignment: persistence::DaIngestServerAssignmentV1,
    format: ResponseFormat,
) -> Result<DaAssignmentReplay, ResponseError> {
    let (ticket, fingerprint) = da_ingest_assignment_replay_identity(&assignment, format)?;
    if app
        .da_receipt_log
        .duplicate_receipt_path(lane_epoch, request.sequence, fingerprint)
        .map_err(|error| {
            ResponseError::from(build_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("failed to check durable duplicate DA receipt: {error}"),
                format,
            ))
        })?
        .is_some()
    {
        return Ok(DaAssignmentReplay::Completed(ticket, fingerprint));
    }
    let key = ReplayKey::new(lane_epoch, request.sequence, fingerprint);
    let (outcome, reservation) = app.da_replay_cache.reserve(key, Instant::now());
    let reservation =
        reservation.map(|r| FreshReplayReservation::new(Arc::clone(&app.da_replay_cache), r));
    if matches!(outcome, ReplayInsertOutcome::Fresh { .. })
        && request.blob_class != BlobClass::TaikaiSegment
    {
        persist_exact_assignment(
            &app.da_ingest.manifest_store_dir,
            request,
            app.da_receipt_signer.public_key(),
            &assignment,
        )
        .map_err(|err| {
            let status = if err.kind() == ErrorKind::AlreadyExists {
                StatusCode::CONFLICT
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            ResponseError::from(build_error_response(
                status,
                &format!("failed to publish durable DA ingest server assignment: {err}"),
                format,
            ))
        })?;
    }
    Ok(DaAssignmentReplay::Reserved(
        assignment,
        fingerprint,
        outcome,
        reservation,
    ))
}
fn preflight_absent_da_replay_slot(
    replay_cache: &ReplayCache,
    request: &DaIngestRequest,
    lane_epoch: LaneEpoch,
    format: ResponseFormat,
) -> Result<Option<Response>, ResponseError> {
    let preflight_fingerprint =
        ReplayFingerprint::from_hash(blake3_hash(&request.signing_digest()));
    let replay_key = ReplayKey::new(lane_epoch, request.sequence, preflight_fingerprint);
    let (outcome, reservation) = replay_cache.reserve(replay_key, Instant::now());
    match outcome {
        ReplayInsertOutcome::Fresh { .. } => {
            let reservation = reservation.expect("fresh replay preflight carries a reservation");
            if !replay_cache.rollback_reservation(reservation) {
                return Err(ResponseError::from(build_error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to roll back temporary DA replay-slot preflight",
                    format,
                )));
            }
            Ok(None)
        }
        ReplayInsertOutcome::StaleSequence { highest_observed } => {
            let message = format!(
                "sequence {} is too far behind; highest observed is {}",
                request.sequence, highest_observed
            );
            Ok(Some(build_error_response(
                StatusCode::CONFLICT,
                &message,
                format,
            )))
        }
        ReplayInsertOutcome::SequenceGap {
            expected_next,
            observed,
        } => {
            let message =
                format!("sequence {observed} skips required next DA sequence {expected_next}");
            Ok(Some(build_error_response(
                StatusCode::CONFLICT,
                &message,
                format,
            )))
        }
        ReplayInsertOutcome::LaneEpochCapacityExceeded { capacity } => {
            let message = format!("global DA replay lane/epoch capacity ({capacity}) is exhausted");
            Ok(Some(build_error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                &message,
                format,
            )))
        }
        ReplayInsertOutcome::ReservationCapacityExceeded { capacity } => {
            let message =
                format!("DA replay in-flight reservation capacity ({capacity}) is exhausted");
            Ok(Some(build_error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                &message,
                format,
            )))
        }
        // While a paid request awaits source admission there is intentionally
        // no durable assignment. The preflight uses the request digest, which
        // differs from the reserved ticket even for an identical retry. Once
        // the request has completed, its assignment tells a retry from a conflict.
        ReplayInsertOutcome::InFlight { .. }
        | ReplayInsertOutcome::ConflictingFingerprint { .. }
            if request.blob_class == BlobClass::TaikaiSegment =>
        {
            Ok(Some(build_error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "another request for this Taikai sequence is still in progress; retry later",
                format,
            )))
        }
        ReplayInsertOutcome::Duplicate { .. }
        | ReplayInsertOutcome::ConflictingFingerprint { .. }
        | ReplayInsertOutcome::InFlight { .. } => Err(ResponseError::from(build_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DA replay cache contains a slot with no durable server assignment",
            format,
        ))),
    }
}

/// HTTP handler for `/v1/da/ingest`.
pub async fn handler_post_da_ingest(
    State(app): State<SharedAppState>,
    Extension(verified_principal): Extension<crate::app_auth::VerifiedCanonicalRequest>,
    headers: HeaderMap,
    utils::extractors::JsonOnly(request): utils::extractors::JsonOnly<DaIngestRequest>,
) -> Result<Response, ResponseError> {
    let format = utils::negotiate_response_format(headers.get(axum::http::header::ACCEPT))
        .map_err(ResponseError::from)?;
    reject_emergency_fast_da_service(app.as_ref(), format)?;
    let authenticated = {
        use iroha_core::state::{StorageReadOnly as _, WorldReadOnly as _};
        let view = app.state.view();
        let world = view.world();
        authenticate_da_ingest_request(
            &request,
            &verified_principal,
            app.state.network_id_ref(),
            |account| world.accounts().get(account).is_some(),
            || world.account_controller(&request.owner),
            || {
                persistence::issued_da_commitment(
                    &app.da_ingest.manifest_store_dir,
                    &request,
                    app.da_receipt_signer.public_key(),
                )
                .ok()
                .flatten()
            },
        )
    };
    let AuthenticatedDaIngest {
        owner: authenticated_owner,
        witnesses,
    } = authenticated.map_err(|(status, message)| {
        ResponseError::from(build_error_response(status, message, format))
    })?;
    let telemetry = app.telemetry_handle();
    let cluster_label = app
        .da_ingest
        .telemetry_cluster_label
        .as_deref()
        .unwrap_or("default");
    validate_request_shape(&request).map_err(|(status, message)| {
        ResponseError::from(build_error_response(status, message, format))
    })?;
    let stream_app = if request.blob_class == BlobClass::TaikaiSegment {
        Some(Arc::clone(&app))
    } else {
        admission_snapshot_for_request(
            app.as_ref(),
            &authenticated_owner,
            request.lane_id,
            request.epoch,
        )
        .map_err(|(status, message)| {
            ResponseError::from(build_error_response(status, &message, format))
        })?;
        None
    };
    let standing = match &stream_app {
        Some(app) if !taikai::stream::is_known(&app.taikai_openings, &request) => Standing::New,
        _ => Standing::Known,
    };
    let _place = stream_app
        .as_ref()
        .map(|app| app.da_ingest_compute_inflight.enter(&authenticated_owner))
        .transpose()
        .map_err(|(status, message)| {
            ResponseError::from(build_error_response(status, &message, format))
        })?;
    let compute_request = request;
    let compute_witnesses = witnesses.clone();
    let (request, prepared, paid) = run_da_ingest_compute_job(
        app.da_ingest_compute_inflight.clone(),
        &authenticated_owner,
        standing,
        move || {
            // Reading the committed block and verifying its outputs can require disk I/O.
            // Bound this work with the payload job, before any replay reservation.
            let paid = stream_app
                .as_ref()
                .map(|app| taikai::stream::authenticate(app, &compute_request))
                .transpose()?;
            let prepared = prepare_da_manifest_request(&compute_request, &compute_witnesses)?;
            // Reconcile this stream before preflight, outside the replay lock.
            // Recovery can authenticate the previous fragment's retained shards.
            if let (Some(app), Some(stream)) = (stream_app.as_ref(), paid) {
                taikai_ingest::recover_pin(
                    &app.da_ingest.manifest_store_dir,
                    stream.binding,
                    &app.da_receipt_log,
                )
                .map_err(|err| {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        format!("failed to recover previous Taikai pin: {err}"),
                    )
                })?;
            }
            Ok((compute_request, prepared, paid))
        },
    )
    .await
    .map_err(|(status, message)| {
        ResponseError::from(build_error_response(status, &message, format))
    })?;
    debug_assert_eq!(request.owner, authenticated_owner);
    let lane_epoch = LaneEpoch::new(request.lane_id, request.epoch);
    let initial_selection = {
        let replay_lifecycle_guard = app.da_replay_lifecycle_lock.lock();
        revalidate_da_ingest_lifecycle(paid, app.as_ref(), &authenticated_owner, &request, format)?;
        if let Some(assignment) =
            load_da_ingest_server_assignment_for_handler(app.as_ref(), &request, format)?
        {
            Some(reserve_da_assignment(
                app.as_ref(),
                &request,
                lane_epoch,
                assignment,
                format,
            )?)
        } else {
            if let Some(response) = preflight_absent_da_replay_slot(
                app.da_replay_cache.as_ref(),
                &request,
                lane_epoch,
                format,
            )? {
                return Ok(response);
            }
            drop(replay_lifecycle_guard);
            None
        }
    };

    let initial_selection = match initial_selection {
        Some(DaAssignmentReplay::Completed(ticket, fingerprint)) => {
            drop(prepared);
            return handle_duplicate_da_ingest(
                paid,
                &app,
                &telemetry,
                request,
                ticket,
                lane_epoch,
                fingerprint,
                witnesses,
                format,
            )
            .await;
        }
        Some(DaAssignmentReplay::Reserved(assignment, fingerprint, outcome, reservation)) => {
            Some((assignment, fingerprint, outcome, reservation))
        }
        None => None,
    };
    let (request, computed, outcome, mut replay_reservation, fingerprint) =
        if let Some((assignment, fingerprint, outcome, replay_reservation)) = initial_selection {
            let media_spool = app.da_ingest.manifest_store_dir.clone();
            let compute_telemetry = telemetry.clone();
            let (request, computed) = run_da_ingest_compute_job(
                app.da_ingest_compute_inflight.clone(),
                &authenticated_owner,
                Standing::Begun,
                move || {
                    let chunking_observer = |elapsed: Duration| {
                        record_da_chunking_metrics(&compute_telemetry, elapsed);
                    };
                    let recovered = recover_da_manifest_artifacts(
                        &request,
                        prepared.canonical_payload.as_slice(),
                        &prepared.chunk_store,
                        &assignment,
                        Some(&chunking_observer),
                    )?;
                    let recovered =
                        recovered.verify_media(&request, paid, &media_spool, &chunking_observer)?;
                    Ok((request, recovered))
                },
            )
            .await
            .map_err(|(status, message)| {
                ResponseError::from(build_error_response(status, &message, format))
            })?;
            (request, computed, outcome, replay_reservation, fingerprint)
        } else {
            let nexus = app.state.nexus_snapshot();
            let committed_height = u64::try_from(app.state.committed_height()).unwrap_or(u64::MAX);
            let governance_metadata_key = app.da_ingest.governance_metadata_key;
            let governance_metadata_key_label = app.da_ingest.governance_metadata_key_label.clone();
            let replication_policy = app.da_ingest.replication_policy.clone();
            let rent_policy = app.da_ingest.rent_policy.clone();
            let server_assignment_signer = app.da_receipt_signer.clone();
            let media_spool = app.da_ingest.manifest_store_dir.clone();
            let compute_telemetry = telemetry.clone();
            let (request, candidate_result) = run_da_ingest_compute_job(
                app.da_ingest_compute_inflight.clone(),
                &authenticated_owner,
                Standing::Begun,
                move || {
                    let chunking_observer = |elapsed: Duration| {
                        record_da_chunking_metrics(&compute_telemetry, elapsed);
                    };
                    let candidate_result = compute_da_manifest_candidate(
                        &request,
                        prepared,
                        &nexus,
                        committed_height,
                        governance_metadata_key.as_ref(),
                        governance_metadata_key_label.as_deref(),
                        &replication_policy,
                        &rent_policy,
                        &server_assignment_signer,
                        Some(&chunking_observer),
                    );
                    let candidate_result = candidate_result.and_then(|computed| {
                        computed.verify_media(&request, paid, &media_spool, &chunking_observer)
                    });
                    Ok((request, candidate_result))
                },
            )
            .await
            .map_err(|(status, message)| {
                ResponseError::from(build_error_response(status, &message, format))
            })?;

            let selection = {
                let _guard = app.da_replay_lifecycle_lock.lock();
                revalidate_da_ingest_lifecycle(
                    paid,
                    app.as_ref(),
                    &authenticated_owner,
                    &request,
                    format,
                )?;
                let selected_assignment = match load_da_ingest_server_assignment_for_handler(
                    app.as_ref(),
                    &request,
                    format,
                )? {
                    Some(assignment) => assignment,
                    None => match &candidate_result {
                        Ok(computed) => computed.server_assignment.clone(),
                        Err((status, message)) => {
                            return Err(ResponseError::from(build_error_response(
                                *status, message, format,
                            )));
                        }
                    },
                };
                reserve_da_assignment(
                    app.as_ref(),
                    &request,
                    lane_epoch,
                    selected_assignment,
                    format,
                )?
            };
            let (selected_assignment, fingerprint, outcome, replay_reservation) = match selection {
                DaAssignmentReplay::Completed(ticket, fingerprint) => {
                    drop(candidate_result);
                    return handle_duplicate_da_ingest(
                        paid,
                        &app,
                        &telemetry,
                        request,
                        ticket,
                        lane_epoch,
                        fingerprint,
                        witnesses,
                        format,
                    )
                    .await;
                }
                DaAssignmentReplay::Reserved(assignment, fingerprint, outcome, reservation) => {
                    (assignment, fingerprint, outcome, reservation)
                }
            };
            let (request, computed) = match candidate_result {
                Ok(computed) if selected_assignment == computed.server_assignment => {
                    (request, computed)
                }
                Ok(computed) => {
                    let DaManifestComputeArtifacts {
                        canonical_payload,
                        chunk_store,
                        ..
                    } = computed;
                    let media_spool = app.da_ingest.manifest_store_dir.clone();
                    let compute_telemetry = telemetry.clone();
                    run_da_ingest_compute_job(
                        app.da_ingest_compute_inflight.clone(),
                        &authenticated_owner,
                        Standing::Begun,
                        move || {
                            let chunking_observer = |elapsed: Duration| {
                                record_da_chunking_metrics(&compute_telemetry, elapsed);
                            };
                            let recovered = recover_da_manifest_artifacts(
                                &request,
                                canonical_payload.as_slice(),
                                &chunk_store,
                                &selected_assignment,
                                Some(&chunking_observer),
                            )?;
                            let recovered = recovered.verify_media(
                                &request,
                                paid,
                                &media_spool,
                                &chunking_observer,
                            )?;
                            Ok((request, recovered))
                        },
                    )
                    .await
                    .map_err(|(status, message)| {
                        ResponseError::from(build_error_response(status, &message, format))
                    })?
                }
                Err(_) => {
                    let media_spool = app.da_ingest.manifest_store_dir.clone();
                    let compute_telemetry = telemetry.clone();
                    let compute_witnesses = witnesses.clone();
                    run_da_ingest_compute_job(
                        app.da_ingest_compute_inflight.clone(),
                        &authenticated_owner,
                        Standing::Begun,
                        move || {
                            let prepared =
                                prepare_da_manifest_request(&request, &compute_witnesses)?;
                            let chunking_observer = |elapsed: Duration| {
                                record_da_chunking_metrics(&compute_telemetry, elapsed);
                            };
                            let recovered = recover_da_manifest_artifacts(
                                &request,
                                prepared.canonical_payload.as_slice(),
                                &prepared.chunk_store,
                                &selected_assignment,
                                Some(&chunking_observer),
                            )?;
                            let recovered = recovered.verify_media(
                                &request,
                                paid,
                                &media_spool,
                                &chunking_observer,
                            )?;
                            Ok((request, recovered))
                        },
                    )
                    .await
                    .map_err(|(status, message)| {
                        ResponseError::from(build_error_response(status, &message, format))
                    })?
                }
            };
            (request, computed, outcome, replay_reservation, fingerprint)
        };
    let DaManifestComputeArtifacts {
        server_assignment,
        proof_scheme,
        canonical_payload: canonical,
        chunk_store,
        manifest,
        enforced_retention,
        retention_mismatch,
        verified_media,
        mut taikai_ssm_payload,
        mut taikai_trm_payload,
        queued_at_secs,
    } = computed;
    debug_assert_eq!(manifest.fingerprint, fingerprint);
    if retention_mismatch {
        warn!(
            blob_class = ?request.blob_class,
            submitted = ?request.retention_policy,
            expected = ?enforced_retention,
            "overriding DA retention policy to match configured network baseline"
        );
    }
    match outcome {
        ReplayInsertOutcome::Fresh { .. } | ReplayInsertOutcome::Duplicate { .. } => {
            let duplicate = matches!(&outcome, ReplayInsertOutcome::Duplicate { .. });
            record_da_rent_quote_metrics(
                &telemetry,
                cluster_label,
                enforced_retention.storage_class,
                // Whole GiB-month units only apply to generic DA. Media rent
                // contributes the actual quote amounts below.
                if paid.is_some() { 0 } else { manifest.rent_gib },
                manifest.rent_months,
                &manifest.manifest.rent_quote,
            );
            if duplicate {
                let (ticket, fingerprint) = (manifest.storage_ticket, manifest.fingerprint);
                drop((canonical, chunk_store, manifest));
                return handle_duplicate_da_ingest(
                    paid,
                    &app,
                    &telemetry,
                    request,
                    ticket,
                    lane_epoch,
                    fingerprint,
                    witnesses,
                    format,
                )
                .await;
            }
            let replay_reservation = replay_reservation
                .take()
                .expect("fresh replay outcome carries a reservation guard");
            let taikai_stream_label =
                matches!(request.blob_class, BlobClass::TaikaiSegment).then(|| {
                    taikai::stream_label_from_metadata(&request.metadata)
                        .unwrap_or_else(|| taikai_ingest::STREAM_LABEL_FALLBACK.to_string())
                });
            let source_spool = app.da_ingest.manifest_store_dir.clone();
            let source_budget = super::source::Budget::new(&app.da_ingest);
            let account_streams: Vec<[u8; 32]> = paid.map_or_else(Vec::new, |paid| {
                app.taikai_openings
                    .other_streams(&paid.binding.transaction_hash)
                    .into_iter()
                    .map(|(transaction, _)| *transaction.as_ref())
                    .collect()
            });
            let finalized_epoch = finalized_source_time(&app.state);
            let media_operator = paid.map(|_| app.da_receipt_signer.public_key().clone());
            let (
                request,
                manifest,
                source_lease,
                pdp_commitment,
                pdp_commitment_bytes,
                pdp_header_value,
                taikai_artifacts,
            ) = run_da_ingest_compute_job(
                app.da_ingest_compute_inflight.clone(),
                &authenticated_owner,
                Standing::Begun,
                move || {
                    let taikai_artifacts = verified_media;
                    let pdp_commitment = compute_pdp_commitment(
                        &manifest.manifest_hash,
                        &manifest.manifest,
                        &chunk_store,
                        queued_at_secs,
                    )?;
                    let pdp_commitment_bytes = encode_pdp_commitment_bytes(&pdp_commitment)?;
                    let pdp_header_value = pdp_commitment_header_value(&pdp_commitment_bytes)?;
                    let source_budget = super::source::Budget {
                        account_streams: &account_streams,
                        ..source_budget
                    };
                    let source_lease = super::source::retain(
                        &source_spool,
                        &request,
                        &chunk_store,
                        &canonical,
                        (&manifest.manifest, manifest.manifest_hash.as_bytes()),
                        (queued_at_secs, finalized_epoch, source_budget),
                        || {
                            if let Some(operator) = &media_operator {
                                persist_exact_assignment(
                                    &source_spool,
                                    &request,
                                    operator,
                                    &server_assignment,
                                )?;
                            }
                            Ok(())
                        },
                    )?;
                    Ok((
                        request,
                        manifest,
                        Arc::new(source_lease),
                        pdp_commitment,
                        pdp_commitment_bytes,
                        pdp_header_value,
                        taikai_artifacts,
                    ))
                },
            )
            .await
            .map_err(|(status, message)| {
                if let Some(stream_label) = taikai_stream_label.as_deref() {
                    taikai::record_taikai_ingest_error(
                        &telemetry,
                        cluster_label,
                        stream_label,
                        status,
                    );
                }
                ResponseError::from(build_error_response(status, &message, format))
            })?;
            let mut spool_batch = DaSpoolBatch::new();
            {
                let spool_dir = app.da_ingest.manifest_store_dir.clone();
                let encoded = manifest.encoded.clone();
                let storage_ticket = manifest.storage_ticket;
                let lane_id = request.lane_id;
                let epoch = request.epoch;
                let sequence = request.sequence;
                spool_batch.push(DaSpoolAction::new("manifest", move || {
                    persistence::persist_manifest_for_sorafs(
                        &spool_dir,
                        &encoded,
                        lane_id,
                        epoch,
                        sequence,
                        &storage_ticket,
                        &fingerprint,
                    )
                    .map(|_| DaSpoolActionOutput::None)
                    .map_err(|err| err.to_string())
                }));
            }
            {
                let spool_dir = app.da_ingest.manifest_store_dir.clone();
                let pdp_commitment = pdp_commitment.clone();
                let storage_ticket = manifest.storage_ticket;
                let lane_id = request.lane_id;
                let epoch = request.epoch;
                let sequence = request.sequence;
                spool_batch.push(DaSpoolAction::new("pdp_commitment", move || {
                    persistence::persist_pdp_commitment(
                        &spool_dir,
                        &pdp_commitment,
                        lane_id,
                        epoch,
                        sequence,
                        &storage_ticket,
                        &fingerprint,
                    )
                    .map(|_| DaSpoolActionOutput::None)
                    .map_err(|err| err.to_string())
                }));
            }
            let stripe_layout = stripe_layout_from_manifest(&manifest.manifest);
            let receipt = build_receipt(
                &app.da_receipt_signer,
                &request,
                queued_at_secs,
                manifest.blob_hash,
                manifest.chunk_root,
                manifest.manifest_hash,
                manifest.storage_ticket,
                pdp_commitment_bytes.clone(),
                manifest.manifest.rent_quote.clone(),
                stripe_layout,
                enforced_retention.clone(),
            )
            .map_err(|(status, message)| {
                ResponseError::from(build_error_response(status, &message, format))
            })?;
            let receipt = persistence::load_or_create_da_ingest_signed_receipt(
                &app.da_ingest.manifest_store_dir,
                &request,
                app.da_receipt_signer.public_key(),
                &receipt,
            )
            .map_err(|err| {
                ResponseError::from(build_error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("failed to establish durable signed DA receipt assignment: {err}"),
                    format,
                ))
            })?;
            let commitment_record = receipt.commitment_record(request.sequence, proof_scheme);
            let commitment_digest = commitment_record.pin_scope_digest();
            let pin_scope =
                build_da_pin_scope(&request, manifest.storage_ticket, manifest.manifest_hash)
                    .map_err(|(status, message)| {
                        ResponseError::from(build_error_response(status, &message, format))
                    })?;
            let pin_scope_authorization =
                submitted_pin_scope_authorization(&request, pin_scope.clone(), &commitment_digest)
                    .map_err(|(status, message)| {
                        ResponseError::from(build_error_response(status, &message, format))
                    })?;
            let pin_intent = if let Some(scope_authorization) = pin_scope_authorization {
                Some(
                    persistence::VerifiedPinIntent::assemble(&witnesses, scope_authorization)
                        .and_then(|candidate| {
                            persistence::select_da_pin_intent_for_persistence(
                                &app.da_ingest.manifest_store_dir,
                                &candidate,
                                &commitment_digest,
                                request.lane_id,
                                request.epoch,
                                request.sequence,
                                &manifest.storage_ticket,
                                &fingerprint,
                                |intent| stored_pin_intent_fails_owner_rule(&app.state, intent),
                            )
                        })
                        .map_err(|err| {
                            let status = pin_intent_failure_status(
                                &err,
                                if err.kind() == ErrorKind::AlreadyExists {
                                    StatusCode::CONFLICT
                                } else {
                                    StatusCode::INTERNAL_SERVER_ERROR
                                },
                            );
                            ResponseError::from(build_error_response(
                                status,
                                &format!("failed to select durable DA pin intent: {err}"),
                                format,
                            ))
                        })?,
                )
            } else {
                match persistence::load_verified_da_pin_intent(
                    &app.da_ingest.manifest_store_dir,
                    request.lane_id,
                    request.epoch,
                    request.sequence,
                    &manifest.storage_ticket,
                    &fingerprint,
                    &commitment_digest,
                    |intent| stored_pin_intent_fails_owner_rule(&app.state, intent),
                ) {
                    Ok(None) => None,
                    Ok(Some(existing)) => {
                        if existing.intent().pin_scope_authorization.scope != pin_scope {
                            return Ok(build_error_response(
                                StatusCode::CONFLICT,
                                "durable DA pin intent is bound to a different pin scope",
                                format,
                            ));
                        }
                        persistence::validate_da_pin_intent_retry_authorization(
                            existing.intent(),
                            &witnesses,
                        )
                        .map_err(|err| {
                            ResponseError::from(build_error_response(
                                StatusCode::CONFLICT,
                                &err.to_string(),
                                format,
                            ))
                        })?;
                        Some(existing)
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => None,
                    Err(err) => {
                        return Err(ResponseError::from(build_error_response(
                            pin_intent_failure_status(&err, StatusCode::INTERNAL_SERVER_ERROR),
                            &format!("failed to recover durable DA pin intent: {err}"),
                            format,
                        )));
                    }
                }
            };
            // Block assembly reads these two files. Paid media never becomes a DA
            // candidate, and its receipt and pin scope carry the same commitment.
            if paid.is_none() {
                let spool_dir = app.da_ingest.manifest_store_dir.clone();
                let commitment_record = commitment_record.clone();
                let storage_ticket = manifest.storage_ticket;
                let lane_id = request.lane_id;
                let epoch = request.epoch;
                let sequence = request.sequence;
                spool_batch.push(DaSpoolAction::new("commitment_record", move || {
                    persistence::persist_da_commitment_record(
                        &spool_dir,
                        &commitment_record,
                        lane_id,
                        epoch,
                        sequence,
                        &storage_ticket,
                        &fingerprint,
                    )
                    .map(|_| DaSpoolActionOutput::None)
                    .map_err(|err| err.to_string())
                }));
            }
            if paid.is_none() {
                let spool_dir = app.da_ingest.manifest_store_dir.clone();
                let commitment_record = commitment_record.clone();
                let pdp_commitment_bytes = pdp_commitment_bytes.clone();
                let storage_ticket = manifest.storage_ticket;
                let lane_id = request.lane_id;
                let epoch = request.epoch;
                let sequence = request.sequence;
                spool_batch.push(DaSpoolAction::new("commitment_schedule", move || {
                    persistence::persist_da_commitment_schedule_entry(
                        &spool_dir,
                        &commitment_record,
                        &pdp_commitment_bytes,
                        lane_id,
                        epoch,
                        sequence,
                        &storage_ticket,
                        &fingerprint,
                    )
                    .map(|_| DaSpoolActionOutput::None)
                    .map_err(|err| err.to_string())
                }));
            }
            {
                let spool_dir = app.da_ingest.manifest_store_dir.clone();
                let pin_scope = pin_scope.clone();
                let storage_ticket = manifest.storage_ticket;
                let lane_id = request.lane_id;
                let epoch = request.epoch;
                let sequence = request.sequence;
                spool_batch.push(DaSpoolAction::new("pin_scope", move || {
                    persistence::persist_da_pin_scope(
                        &spool_dir,
                        &pin_scope,
                        lane_id,
                        epoch,
                        sequence,
                        &storage_ticket,
                        &fingerprint,
                    )
                    .map(|_| DaSpoolActionOutput::None)
                    .map_err(|err| err.to_string())
                }));
            }
            // Paid media installs its intent with its slot under the stream lock,
            // after the signed receipt and all media artifacts are durable.
            let (paid_pin, selected_pin) = if paid.is_some() {
                (pin_intent, None)
            } else {
                let selected = pin_intent.map(|candidate| {
                    queue_da_receipt_pin(
                        &mut spool_batch,
                        app.da_ingest.manifest_store_dir.clone(),
                        &commitment_record,
                        commitment_digest,
                        fingerprint,
                        candidate,
                    )
                });
                (None, selected)
            };
            if let Some(VerifiedMedia {
                envelope: taikai,
                signing: ssm_outcome,
                routing,
            }) = taikai_artifacts
            {
                {
                    let spool_dir = app.da_ingest.manifest_store_dir.clone();
                    let envelope_bytes = taikai.envelope_bytes.clone();
                    let storage_ticket = manifest.storage_ticket;
                    let lane_id = request.lane_id;
                    let epoch = request.epoch;
                    let sequence = request.sequence;
                    spool_batch.push(DaSpoolAction::new("taikai_envelope", move || {
                        taikai_ingest::persist_envelope(
                            &spool_dir,
                            lane_id,
                            epoch,
                            sequence,
                            &storage_ticket,
                            &fingerprint,
                            &envelope_bytes,
                        )
                        .map(|_| DaSpoolActionOutput::None)
                        .map_err(|err| err.to_string())
                    }));
                }
                {
                    let spool_dir = app.da_ingest.manifest_store_dir.clone();
                    let indexes_json = taikai.indexes_json.clone();
                    let storage_ticket = manifest.storage_ticket;
                    let lane_id = request.lane_id;
                    let epoch = request.epoch;
                    let sequence = request.sequence;
                    spool_batch.push(DaSpoolAction::new("taikai_indexes", move || {
                        taikai_ingest::persist_indexes(
                            &spool_dir,
                            lane_id,
                            epoch,
                            sequence,
                            &storage_ticket,
                            &fingerprint,
                            &indexes_json,
                        )
                        .map(|_| DaSpoolActionOutput::None)
                        .map_err(|err| err.to_string())
                    }));
                }
                let ssm_bytes = taikai_ssm_payload.take().ok_or_else(|| {
                    build_error_response(
                        StatusCode::BAD_REQUEST,
                        "metadata entry `taikai.ssm` is required for Taikai segments",
                        format,
                    )
                })?;
                {
                    let spool_dir = app.da_ingest.manifest_store_dir.clone();
                    let ssm_bytes_for_spool = ssm_bytes.clone();
                    let storage_ticket = manifest.storage_ticket;
                    let lane_id = request.lane_id;
                    let epoch = request.epoch;
                    let sequence = request.sequence;
                    spool_batch.push(DaSpoolAction::new("taikai_ssm", move || {
                        taikai_ingest::persist_ssm(
                            &spool_dir,
                            lane_id,
                            epoch,
                            sequence,
                            &storage_ticket,
                            &fingerprint,
                            &ssm_bytes_for_spool,
                        )
                        .map(|_| DaSpoolActionOutput::None)
                        .map_err(|err| err.to_string())
                    }));
                }
                iroha_logger::info!(
                    manifest_hash = %hex::encode(manifest.manifest_hash.as_ref()),
                    alias = %ssm_outcome.alias_label,
                    ssm_digest = %hex::encode(ssm_outcome.ssm_digest.as_ref()),
                    "accepted Taikai signing manifest"
                );
                if let (Some(trm_bytes), Some(routing_manifest)) =
                    (taikai_trm_payload.take(), routing)
                {
                    let manifest_digest_hex = hex::encode(blake3_hash(&trm_bytes).as_bytes());
                    let lineage_guard = taikai_ingest::TrmLineageGuard::new(
                        &app.da_ingest.manifest_store_dir,
                        &routing_manifest.alias_binding,
                    )
                    .map_err(|(status, message): (StatusCode, String)| {
                        ResponseError::from(build_error_response(status, &message, format))
                    })?;
                    let lineage_validation = if let Some(guard) = lineage_guard.as_ref() {
                        guard
                            .validate_ingest_retry(
                                &routing_manifest,
                                &manifest_digest_hex,
                                request.lane_id,
                                request.epoch,
                                request.sequence,
                                &manifest.storage_ticket,
                                &fingerprint,
                                &trm_bytes,
                            )
                            .map_err(|(status, message): (StatusCode, String)| {
                                ResponseError::from(build_error_response(status, &message, format))
                            })?
                    } else {
                        taikai_ingest::TrmLineageValidation::Fresh
                    };
                    let spool_dir = app.da_ingest.manifest_store_dir.clone();
                    let storage_ticket = manifest.storage_ticket;
                    let lane_id = request.lane_id;
                    let epoch = request.epoch;
                    let sequence = request.sequence;
                    let trm_bytes_for_spool = trm_bytes.clone();
                    spool_batch.push(DaSpoolAction::new("taikai_trm", move || {
                        if matches!(
                            lineage_validation,
                            taikai_ingest::TrmLineageValidation::ExactArtifactRetry
                        ) {
                            taikai_ingest::validate_existing_trm_retry_artifact(
                                &spool_dir,
                                lane_id,
                                epoch,
                                sequence,
                                &storage_ticket,
                                &fingerprint,
                                &trm_bytes_for_spool,
                            )
                            .map_err(|err| err.to_string())?;
                            return Ok(DaSpoolActionOutput::None);
                        }
                        taikai_ingest::persist_trm(
                            &spool_dir,
                            lane_id,
                            epoch,
                            sequence,
                            &storage_ticket,
                            &fingerprint,
                            &trm_bytes_for_spool,
                        )
                        .map_err(|err| err.to_string())?;
                        Ok(DaSpoolActionOutput::None)
                    }));
                }
                taikai::record_taikai_ingest_metrics(&telemetry, cluster_label, &taikai.telemetry);
            }
            {
                let receipt_log = Arc::clone(&app.da_receipt_log);
                let replay_lifecycle_lock = Arc::clone(&app.da_replay_lifecycle_lock);
                let state = Arc::clone(&app.state);
                let receipt = receipt.clone();
                let sequence = request.sequence;
                let owner = authenticated_owner.clone();
                let lane_id = request.lane_id;
                let epoch = request.epoch;
                let mut replay_reservation = replay_reservation;
                let taikai_ready = paid.zip(paid_pin.as_ref()).map(|(stream, intent)| {
                    (
                        app.da_ingest.manifest_store_dir.clone(),
                        stream.binding,
                        intent.clone(),
                        request.metadata.clone(),
                        telemetry.clone(),
                        cluster_label.to_owned(),
                    )
                });
                // The durable receipt and replay cursor commit only after every
                // artifact required by this ingest has been written successfully. Moving the
                // reservation into the queued action keeps it live if the HTTP future is
                // cancelled after the spool worker accepts the batch.
                let commit_lease = Arc::clone(&source_lease);
                let window =
                    paid.map(|paid| StreamWindow::new(app.as_ref(), paid, lane_epoch, sequence));
                let commit_pin = selected_pin.clone();
                let spool_dir = app.da_ingest.manifest_store_dir.clone();
                spool_batch.push_commit(DaSpoolAction::new("receipt_log", move || {
                    // Wait for this stream before taking the lock that all requests share.
                    let taikai_ready = match taikai_ready {
                        Some((spool_dir, stream, intent, metadata, metrics, cluster)) => {
                            match taikai_ingest::stream_guard(&spool_dir, &stream.alias_binding()) {
                                Ok(guard) => Some((guard, intent, metadata, metrics, cluster)),
                                Err(error) => {
                                    let (status, message) = publication_failure(&error);
                                    return Ok(DaSpoolActionOutput::Refused(status, message));
                                }
                            }
                        }
                        None => None,
                    };
                    let _lifecycle_guard = replay_lifecycle_lock.lock();
                    let mut commit = DaReceiptCommit {
                        log: &receipt_log,
                        replay: &mut replay_reservation,
                        spool_dir: &spool_dir,
                        selected: commit_pin.as_deref().and_then(OnceLock::get),
                    };
                    let committed = |ticket: &StorageTicketId| {
                        use iroha_core::state::{StorageReadOnly as _, WorldReadOnly as _};
                        state
                            .view()
                            .world()
                            .da_pin_intents_by_ticket()
                            .get(ticket)
                            .map(|entry| entry.intent.clone())
                    };
                    commit_lease
                        .require_live(finalized_source_time(&state))
                        .map_err(|err| err.to_string())?;
                    // Paid media is authorized by the committed stream opening.
                    // Only ordinary DA producers participate in epoch retirement.
                    let authority = || {
                        if let Some(stream) = paid {
                            return stream.is_current(&state).then_some(None).ok_or_else(|| {
                                "Taikai opening transaction changed during durable commit"
                                    .to_owned()
                            });
                        }
                        super::committed_da_ingest_admission_snapshot(&state).map(Some)
                    };
                    if let Some(window) = &window
                        && let Err((status, message)) =
                            window.require_open(finalized_source_time(&state))
                    {
                        return Ok(DaSpoolActionOutput::Refused(status, message));
                    }
                    if let Some(snapshot) = authority()? {
                        if !snapshot.is_configured() {
                            return Err(
                                "DA ingest admission policy was removed before durable commit"
                                    .into(),
                            );
                        }
                        if !snapshot.authorizes(&owner, lane_id, epoch) {
                            return Err(commit.retire(
                                &snapshot,
                                committed,
                                "DA ingest authorization was retired before durable commit".into(),
                            ));
                        }
                        reconcile_da_replay_state(
                            &snapshot,
                            receipt_log.as_ref(),
                            &commit.replay.cache,
                        )?;
                    }
                    let outcome =
                        match receipt_log.append(lane_epoch, sequence, &receipt, fingerprint) {
                            Ok(outcome) => outcome,
                            Err(error) => {
                                return Err(commit.recover_append_error(
                                    ReplayKey::new(lane_epoch, sequence, fingerprint),
                                    &owner,
                                    authority,
                                    committed,
                                    error.to_string(),
                                ));
                            }
                        };
                    if let Some(snapshot) = authority()?
                        && !snapshot.authorizes(&owner, lane_id, epoch)
                    {
                        return Err(commit.retire(
                            &snapshot,
                            committed,
                            "DA ingest authorization changed during durable commit".into(),
                        ));
                    }
                    commit.replay.resolve_receipt_outcome(&outcome);
                    if matches!(
                        &outcome,
                        ReceiptInsertOutcome::Stored { .. }
                            | ReceiptInsertOutcome::Duplicate { .. }
                    ) && let Some((mut guard, intent, metadata, metrics, cluster)) = taikai_ready
                    {
                        // The receipt is durable, so the same request can finish this later.
                        if let Err(error) = taikai_ingest::publish_segment(
                            &mut guard,
                            &intent,
                            &metadata,
                            (&metrics, &cluster),
                        ) {
                            let (status, message) = publication_failure(&error);
                            return Ok(DaSpoolActionOutput::Refused(status, message));
                        }
                    }
                    Ok(DaSpoolActionOutput::ReceiptOutcome(outcome))
                }));
            }
            let spool_report = flush_da_spool_batch(app.as_ref(), spool_batch).await;
            log_da_spool_failures(&spool_report);
            let mut receipt_log_recorded = false;
            for action in spool_report.actions() {
                if let Some(DaSpoolActionOutput::ReceiptOutcome(outcome)) = action.output() {
                    receipt_log_recorded = true;
                    record_da_receipt_metrics(&telemetry, lane_epoch, request.sequence, outcome);
                }
            }
            if !receipt_log_recorded {
                record_da_receipt_error_metrics(&telemetry, lane_epoch, request.sequence);
            }
            if let Some(response) = da_spool_rejection_response(&spool_report, format) {
                return Ok(response);
            }
            let pin_intent = paid_pin
                .as_ref()
                .or_else(|| selected_pin.as_deref().and_then(OnceLock::get));
            if let Some(intent) = pin_intent {
                source_lease
                    .require_live(finalized_source_time(&app.state))
                    .map_err(|err| {
                        ResponseError::from(build_error_response(
                            StatusCode::CONFLICT,
                            &err.to_string(),
                            format,
                        ))
                    })?;
                // Live publication has a producer-confirmed local pin. Consensus
                // archival admission belongs to the separate DA producer protocol.
                if paid.is_none() {
                    enqueue_da_candidate(
                        app.as_ref(),
                        &commitment_record,
                        intent.intent(),
                        format,
                    )?;
                }
            }
            let response = DaIngestResponse {
                status: if pin_intent.is_some() {
                    if paid.is_some() {
                        "published"
                    } else {
                        "accepted"
                    }
                } else {
                    "pending_pin_authorization"
                },
                duplicate,
                receipt: Some(receipt),
                pin_scope: Some(DaPinScopeProposalV1::new(pin_scope, commitment_digest)),
            };
            let mut http_response = utils::respond_with_format(&(response), format);
            if pin_intent.is_some() {
                http_response.extensions_mut().insert(AcceptedDaIngest);
            }
            http_response.headers_mut().insert(
                HeaderName::from_static(HEADER_SORA_PDP_COMMITMENT),
                pdp_header_value,
            );
            Ok(with_status(http_response, StatusCode::ACCEPTED))
        }
        ReplayInsertOutcome::StaleSequence { highest_observed } => {
            let message = format!(
                "sequence {} is too far behind; highest observed is {}",
                request.sequence, highest_observed
            );
            Ok(build_error_response(StatusCode::CONFLICT, &message, format))
        }
        ReplayInsertOutcome::SequenceGap {
            expected_next,
            observed,
        } => {
            let message =
                format!("sequence {observed} skips required next DA sequence {expected_next}");
            Ok(build_error_response(StatusCode::CONFLICT, &message, format))
        }
        ReplayInsertOutcome::ConflictingFingerprint { .. } => Ok(build_error_response(
            StatusCode::CONFLICT,
            "sequence already used for a different manifest",
            format,
        )),
        ReplayInsertOutcome::InFlight { .. } => Ok(build_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "an identical DA ingest is still in flight; retry after it completes",
            format,
        )),
        ReplayInsertOutcome::LaneEpochCapacityExceeded { capacity } => {
            let message = format!("global DA replay lane/epoch capacity ({capacity}) is exhausted");
            Ok(build_error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                &message,
                format,
            ))
        }
        ReplayInsertOutcome::ReservationCapacityExceeded { capacity } => {
            let message =
                format!("DA replay in-flight reservation capacity ({capacity}) is exhausted");
            Ok(build_error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                &message,
                format,
            ))
        }
    }
}
/// Only authenticated committed time can release DA source custody.
pub(super) fn finalized_source_time(state: &iroha_core::state::State) -> u64 {
    state.latest_block_creation_time_ms_fast().unwrap_or(0) / 1000
}

#[derive(Debug)]
struct DuplicateDaArtifacts {
    source: super::source::VerifiedSource,
    commitment: DaCommitmentRecord,
    receipt_path: PathBuf,
    receipt: DaIngestReceipt,
    pdp_commitment_bytes: Vec<u8>,
    pin_scope: DaPinScopeV1,
    pin_intent: Option<persistence::VerifiedPinIntent>,
}
#[derive(Debug)]
enum DuplicateDaArtifactsError {
    Client(StatusCode, String),
    Conflict(String),
    Internal(eyre::Report),
}
impl std::fmt::Display for DuplicateDaArtifactsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Client(_, message) | Self::Conflict(message) => formatter.write_str(message),
            Self::Internal(error) => std::fmt::Display::fmt(error, formatter),
        }
    }
}
impl std::error::Error for DuplicateDaArtifactsError {}

fn duplicate_da_artifacts_response_error(
    error: DuplicateDaArtifactsError,
    internal_context: &str,
    format: ResponseFormat,
) -> ResponseError {
    let (status, message) = match error {
        DuplicateDaArtifactsError::Client(status, message) => (status, message),
        DuplicateDaArtifactsError::Conflict(message) => (StatusCode::CONFLICT, message),
        DuplicateDaArtifactsError::Internal(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("{internal_context}: {error}"),
        ),
    };
    ResponseError::from(build_error_response(status, &message, format))
}

#[allow(clippy::too_many_arguments)]
fn load_duplicate_da_artifacts(
    receipt_log: &persistence::DaReceiptLog,
    spool_dir: &Path,
    lane_epoch: LaneEpoch,
    sequence: u64,
    storage_ticket: &StorageTicketId,
    fingerprint: ReplayFingerprint,
    request: &DaIngestRequest,
    owner_rule_refuses: impl FnOnce(&DaPinIntent) -> bool,
) -> Result<DuplicateDaArtifacts, DuplicateDaArtifactsError> {
    let pin_scope = persistence::load_da_pin_scope(
        spool_dir,
        lane_epoch.lane_id,
        lane_epoch.epoch,
        sequence,
        storage_ticket,
        &fingerprint,
    )
    .wrap_err("failed to load duplicate DA pin-scope artifact")
    .map_err(DuplicateDaArtifactsError::Internal)?;
    if !pin_scope.matches_authorization(&request.authorization()) {
        return Err(DuplicateDaArtifactsError::Conflict(
            "completed DA ingest identity conflicts with the submitted request".to_owned(),
        ));
    }
    let manifest_artifact =
        persistence::load_manifest_artifact_from_spool(spool_dir, storage_ticket)
            .wrap_err("failed to load duplicate DA manifest artifact")
            .map_err(DuplicateDaArtifactsError::Internal)?;
    let manifest_hash = BlobDigest::from_hash(blake3_hash(&manifest_artifact.bytes));
    if pin_scope.manifest_hash.as_bytes() != manifest_hash.as_bytes() {
        return Err(DuplicateDaArtifactsError::Internal(eyre!(
            "duplicate DA pin scope manifest digest does not match durable manifest"
        )));
    }
    let pdp_commitment_bytes = persistence::load_pdp_commitment_for_manifest_artifact(
        spool_dir,
        &manifest_artifact,
        &manifest_hash,
    )
    .wrap_err("failed to load duplicate DA PDP commitment artifact")
    .map_err(DuplicateDaArtifactsError::Internal)?;
    let (receipt_path, receipt) = receipt_log
        .inspect_duplicate_receipt(lane_epoch, sequence, fingerprint, None)
        .wrap_err("failed to load duplicate DA receipt")
        .map_err(DuplicateDaArtifactsError::Internal)?
        .ok_or_else(|| {
            DuplicateDaArtifactsError::Internal(eyre!("duplicate DA receipt was not found"))
        })?;
    if receipt.storage_ticket != *storage_ticket {
        return Err(DuplicateDaArtifactsError::Internal(eyre!(
            "duplicate DA receipt storage ticket does not match replay fingerprint"
        )));
    }
    if receipt.manifest_hash != manifest_hash {
        return Err(DuplicateDaArtifactsError::Internal(eyre!(
            "duplicate DA receipt manifest hash does not match durable manifest"
        )));
    }
    if receipt.pdp_commitment.as_deref() != Some(pdp_commitment_bytes.as_slice()) {
        return Err(DuplicateDaArtifactsError::Internal(eyre!(
            "duplicate DA receipt PDP commitment does not match durable PDP artifact"
        )));
    }

    let commitment = receipt.commitment_record(sequence, DaProofScheme::SorafsPorBlake3);
    if receipt.retention_policy != manifest_artifact.manifest.retention_policy {
        return Err(DuplicateDaArtifactsError::Internal(eyre!(
            "durable DA receipt, manifest, and signed commitment scope disagree"
        )));
    }
    // A durable pin intent's producer witnesses must cover this receipt's exact commitment.
    let pin_intent = load_duplicate_pin_intent(
        spool_dir,
        lane_epoch,
        sequence,
        &pin_scope,
        &fingerprint,
        &commitment.pin_scope_digest(),
        owner_rule_refuses,
    )?;
    let source = super::source::verify_completion(
        spool_dir,
        &manifest_artifact.manifest,
        manifest_hash.as_bytes(),
        receipt.queued_at_unix,
    )
    .map_err(|error| match error.kind() {
        ErrorKind::WouldBlock => {
            DuplicateDaArtifactsError::Client(StatusCode::SERVICE_UNAVAILABLE, error.to_string())
        }
        ErrorKind::InvalidInput => {
            DuplicateDaArtifactsError::Client(StatusCode::CONFLICT, error.to_string())
        }
        _ => DuplicateDaArtifactsError::Internal(eyre!(
            "failed to authenticate duplicate DA source inventory: {error}"
        )),
    })?;
    Ok(DuplicateDaArtifacts {
        source,
        commitment,
        receipt_path,
        receipt,
        pdp_commitment_bytes,
        pin_scope,
        pin_intent,
    })
}
fn load_duplicate_pin_intent(
    spool_dir: &Path,
    lane_epoch: LaneEpoch,
    sequence: u64,
    pin_scope: &DaPinScopeV1,
    fingerprint: &ReplayFingerprint,
    commitment_digest: &BlobDigest,
    owner_rule_refuses: impl FnOnce(&DaPinIntent) -> bool,
) -> Result<Option<persistence::VerifiedPinIntent>, DuplicateDaArtifactsError> {
    let pin_intent = match persistence::load_verified_da_pin_intent(
        spool_dir,
        lane_epoch.lane_id,
        lane_epoch.epoch,
        sequence,
        &pin_scope.storage_ticket,
        fingerprint,
        commitment_digest,
        owner_rule_refuses,
    ) {
        Ok(intent) => intent,
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) if persistence::witness_implementation_unavailable(&error).is_some() => {
            return Err(unverifiable_pin_intent_witnesses(&error));
        }
        Err(error) => {
            return Err(DuplicateDaArtifactsError::Internal(eyre!(
                "failed to load duplicate DA pin-intent artifact: {error}"
            )));
        }
    };
    if pin_intent
        .as_ref()
        .is_some_and(|intent| intent.intent().pin_scope_authorization.scope != *pin_scope)
    {
        return Err(DuplicateDaArtifactsError::Internal(eyre!(
            "duplicate DA pin intent does not match the durable producer scope"
        )));
    }
    Ok(pin_intent)
}
/// A durable pin intent whose witnesses this build cannot verify: a local refusal (503),
/// never a verdict on the intent.
fn unverifiable_pin_intent_witnesses(error: &std::io::Error) -> DuplicateDaArtifactsError {
    DuplicateDaArtifactsError::Client(
        StatusCode::SERVICE_UNAVAILABLE,
        format!("DA pin-intent witnesses cannot be verified by this node: {error}"),
    )
}
/// Classify a failed pin-intent selection on the duplicate path: a missing witness
/// implementation defers (503), a replay slot bound to another signed identity conflicts
/// (409), and anything else is internal.
fn selected_duplicate_pin_intent_failure(error: std::io::Error) -> DuplicateDaArtifactsError {
    if persistence::witness_implementation_unavailable(&error).is_some() {
        unverifiable_pin_intent_witnesses(&error)
    } else if error.kind() == ErrorKind::AlreadyExists {
        DuplicateDaArtifactsError::Conflict(error.to_string())
    } else {
        DuplicateDaArtifactsError::Internal(eyre!(
            "failed to select canonical DA pin intent: {error}"
        ))
    }
}

#[cfg(test)]
fn load_duplicate_da_artifacts_if_receipt_present(
    receipt_log: &persistence::DaReceiptLog,
    spool_dir: &Path,
    lane_epoch: LaneEpoch,
    sequence: u64,
    storage_ticket: &StorageTicketId,
    fingerprint: ReplayFingerprint,
    request: &DaIngestRequest,
) -> Result<Option<DuplicateDaArtifacts>, DuplicateDaArtifactsError> {
    if receipt_log
        .receipt_for_duplicate(lane_epoch, sequence, fingerprint)
        .wrap_err("failed to check durable DA receipt log for duplicate")
        .map_err(DuplicateDaArtifactsError::Internal)?
        .is_none()
    {
        return Ok(None);
    }
    load_duplicate_da_artifacts(
        receipt_log,
        spool_dir,
        lane_epoch,
        sequence,
        storage_ticket,
        fingerprint,
        request,
        |_| false,
    )
    .map(Some)
}
#[allow(clippy::too_many_arguments)]
async fn handle_duplicate_da_ingest(
    paid: Option<PaidStream>,
    app: &SharedAppState,
    telemetry: &MaybeTelemetry,
    request: DaIngestRequest,
    ticket: StorageTicketId,
    lane_epoch: LaneEpoch,
    fingerprint: ReplayFingerprint,
    witnesses: DaIngestWitnessesVerified,
    format: ResponseFormat,
) -> Result<Response, ResponseError> {
    let limiter = app.da_ingest_compute_inflight.clone();
    let app = Arc::clone(app);
    let telemetry = telemetry.clone();
    let owner = request.owner.clone();
    run_da_ingest_compute_job(limiter, &owner, Standing::Begun, move || {
        Ok(complete_verified_da_duplicate(
            paid,
            &app,
            &telemetry,
            &request,
            ticket,
            lane_epoch,
            fingerprint,
            witnesses,
            format,
        ))
    })
    .await
    .map_err(|(status, message)| {
        ResponseError::from(build_error_response(status, &message, format))
    })?
}

#[allow(clippy::too_many_arguments)]
fn complete_verified_da_duplicate(
    paid: Option<PaidStream>,
    app: &crate::AppState,
    telemetry: &MaybeTelemetry,
    request: &DaIngestRequest,
    ticket: StorageTicketId,
    lane_epoch: LaneEpoch,
    fingerprint: ReplayFingerprint,
    witnesses: DaIngestWitnessesVerified,
    format: ResponseFormat,
) -> Result<Response, ResponseError> {
    // No global replay guard during manifest/shard I/O. The blocking task owns its permit
    // through the final replay decision even if the caller drops its HTTP request future.
    let mut artifacts = load_duplicate_da_artifacts(
        app.da_receipt_log.as_ref(),
        &app.da_ingest.manifest_store_dir,
        lane_epoch,
        request.sequence,
        &ticket,
        fingerprint,
        request,
        |intent| stored_pin_intent_fails_owner_rule(&app.state, intent),
    )
    .map_err(|err| {
        duplicate_da_artifacts_response_error(
            err,
            "failed to recover verified duplicate DA artifacts",
            format,
        )
    })?;
    let publication = |err: std::io::Error| {
        let (status, message) = publication_failure(&err);
        ResponseError::from(build_error_response(status, &message, format))
    };
    // Wait for this stream before taking the lock that all requests share.
    let mut stream_lock = paid
        .map(|stream| {
            taikai_ingest::stream_guard(
                &app.da_ingest.manifest_store_dir,
                &stream.binding.alias_binding(),
            )
        })
        .transpose()
        .map_err(publication)?;
    let _guard = app.da_replay_lifecycle_lock.lock();
    artifacts
        .source
        .lease
        .require_live(finalized_source_time(&app.state))
        .map_err(|err| {
            ResponseError::from(build_error_response(
                StatusCode::CONFLICT,
                &err.to_string(),
                format,
            ))
        })?;
    artifacts.source.revalidate().map_err(|err| {
        ResponseError::from(build_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            &format!("verified DA source changed before replay adoption: {err}"),
            format,
        ))
    })?;
    revalidate_da_ingest_lifecycle(paid, app, &request.owner, request, format)?;
    let current = app
        .da_receipt_log
        .adopt_duplicate_receipt(
            lane_epoch,
            request.sequence,
            fingerprint,
            Some(&artifacts.receipt),
        )
        .map_err(|err| {
            ResponseError::from(build_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("failed to recheck verified DA receipt: {err}"),
                format,
            ))
        })?;
    if !current.is_some_and(|(path, receipt)| {
        path == artifacts.receipt_path && receipt == artifacts.receipt
    }) {
        return Err(ResponseError::from(build_error_response(
            StatusCode::CONFLICT,
            "verified DA receipt is no longer active",
            format,
        )));
    }
    // Another authorized request may have installed the pin while this one verified shards.
    artifacts.pin_intent = load_duplicate_pin_intent(
        &app.da_ingest.manifest_store_dir,
        lane_epoch,
        request.sequence,
        &artifacts.pin_scope,
        &fingerprint,
        &artifacts.commitment.pin_scope_digest(),
        |intent| stored_pin_intent_fails_owner_rule(&app.state, intent),
    )
    .map_err(|err| {
        duplicate_da_artifacts_response_error(err, "failed to recheck duplicate pin", format)
    })?;
    adopt_recovered_da_receipt_in_replay_cache(
        app.da_replay_cache.as_ref(),
        lane_epoch,
        request.sequence,
        fingerprint,
    )
    .map_err(|err| {
        ResponseError::from(build_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            &format!("failed to reconcile recovered DA replay cache state: {err}"),
            format,
        ))
    })?;
    let (artifacts, finalized) = finalize_duplicate_da_pin_intent(
        &app.da_ingest.manifest_store_dir,
        request,
        lane_epoch,
        fingerprint,
        artifacts,
        &witnesses,
        |intent| stored_pin_intent_fails_owner_rule(&app.state, intent),
    )
    .map_err(|err| {
        duplicate_da_artifacts_response_error(err, "failed to finalize DA pin intent", format)
    })?;
    if let (Some(stream_lock), Some(intent)) = (&mut stream_lock, &artifacts.pin_intent) {
        taikai_ingest::publish_segment(
            stream_lock,
            intent,
            &request.metadata,
            (
                telemetry,
                app.da_ingest
                    .telemetry_cluster_label
                    .as_deref()
                    .unwrap_or("default"),
            ),
        )
        .map_err(publication)?;
    }
    duplicate_da_ingest_response_from_artifacts(
        paid,
        app,
        telemetry,
        lane_epoch,
        request.sequence,
        artifacts,
        finalized,
        format,
    )
}
/// Finalize the pin intent of a duplicate ingest. The request's authorization was verified by
/// its authentication (`witnesses`, which carries it) and the submitted pin scope is verified
/// once here; neither is verified again by selection or persistence, and the stored intent is
/// returned by persistence instead of being read back and verified again.
///
/// A stored intent whose witness sets fail its owner's rule (`owner_rule_refuses`)
/// is released before comparing the retry ([`keep_stored_pin_intent`]).
/// A paid Taikai pin becomes durable only through
/// [`taikai_ingest::publish_segment`], under the stream lock.
fn finalize_duplicate_da_pin_intent(
    spool_dir: &Path,
    request: &DaIngestRequest,
    lane_epoch: LaneEpoch,
    fingerprint: ReplayFingerprint,
    mut artifacts: DuplicateDaArtifacts,
    witnesses: &DaIngestWitnessesVerified,
    owner_rule_refuses: impl Fn(&DaPinIntent) -> bool,
) -> Result<(DuplicateDaArtifacts, bool), DuplicateDaArtifactsError> {
    artifacts
        .source
        .revalidate()
        .wrap_err("verified DA publication marker changed before finalization")
        .map_err(DuplicateDaArtifactsError::Internal)?;
    let commitment_digest = artifacts.commitment.pin_scope_digest();
    let submitted_scope_authorization =
        submitted_pin_scope_authorization(request, artifacts.pin_scope.clone(), &commitment_digest)
            .map_err(|(status, message)| DuplicateDaArtifactsError::Client(status, message))?;
    let select = |candidate: &persistence::VerifiedPinIntent| {
        persistence::select_da_pin_intent_for_persistence(
            spool_dir,
            candidate,
            &commitment_digest,
            lane_epoch.lane_id,
            lane_epoch.epoch,
            request.sequence,
            &artifacts.pin_scope.storage_ticket,
            &fingerprint,
            &owner_rule_refuses,
        )
    };
    let existing = match artifacts.pin_intent.take() {
        Some(existing) => keep_stored_pin_intent(spool_dir, existing, &owner_rule_refuses)
            .wrap_err("failed to release a stored DA pin intent its owner's rule refuses")
            .map_err(DuplicateDaArtifactsError::Internal)?,
        None => None,
    };
    if let Some(existing) = existing {
        persistence::validate_da_pin_intent_retry_authorization(existing.intent(), witnesses)
            .map_err(|err| DuplicateDaArtifactsError::Conflict(err.to_string()))?;
        artifacts.pin_intent = if let Some(scope_authorization) = submitted_scope_authorization {
            let candidate =
                persistence::VerifiedPinIntent::assemble(witnesses, scope_authorization)
                    .map_err(selected_duplicate_pin_intent_failure)?;
            Some(select(&candidate).map_err(selected_duplicate_pin_intent_failure)?)
        } else {
            Some(existing)
        };
    } else {
        let Some(scope_authorization) = submitted_scope_authorization else {
            return Ok((artifacts, false));
        };
        let candidate = persistence::VerifiedPinIntent::assemble(witnesses, scope_authorization)
            .map_err(selected_duplicate_pin_intent_failure)?;
        let intent = select(&candidate).map_err(selected_duplicate_pin_intent_failure)?;
        if request.blob_class == BlobClass::TaikaiSegment {
            // The caller must commit this candidate through publish_segment.
            // A late witness for a closed window must never create an intent.
            artifacts.pin_intent = Some(intent);
            return Ok((artifacts, true));
        }
        let stored = persistence::store_da_pin_intent(
            spool_dir,
            &intent,
            &commitment_digest,
            lane_epoch.lane_id,
            lane_epoch.epoch,
            request.sequence,
            &artifacts.pin_scope.storage_ticket,
            &fingerprint,
        )
        .wrap_err("failed to persist producer-authorized DA pin intent")
        .map_err(DuplicateDaArtifactsError::Internal)?;
        artifacts.pin_intent = Some(stored);
    }
    Ok((artifacts, true))
}
/// Release a stored pin when its witness keys alone prove the owner rule fails.
/// Core would refuse the same keys on every proposal.
///
/// # Errors
///
/// A failed release ([`persistence::release_da_pin_intent`]); the intent may still be stored
/// and a retry releases it again.
fn keep_stored_pin_intent(
    spool_dir: &Path,
    existing: persistence::VerifiedPinIntent,
    owner_rule_refuses: impl Fn(&DaPinIntent) -> bool,
) -> std::io::Result<Option<persistence::VerifiedPinIntent>> {
    if !owner_rule_refuses(existing.intent()) {
        return Ok(Some(existing));
    }
    persistence::release_da_pin_intent(spool_dir, existing.intent())?;
    Ok(None)
}
/// Whether a pin intent's witness sets fail its owner's rule by their keys alone, which Core
/// refuses at every proposal as `UnauthorizedOwner` or `UnauthorizedPinScopeOwner`, a completed
/// refusal. An unknown owner is not judged here: its registration can change.
fn pin_intent_fails_owner_rule(
    intent: &DaPinIntent,
    owner_registered: impl Fn(&AccountId) -> bool,
    owner_controller: impl Fn(&AccountId) -> Option<iroha_data_model::account::AccountController>,
) -> bool {
    matches!(
        iroha_core::da::check_pin_owner_witnesses(
            &intent.authorization.owner,
            &intent.authorization.signatures,
            Some(&intent.pin_scope_authorization.signatures),
            owner_registered,
            owner_controller,
        ),
        Err(iroha_core::da::PinOwnerWitnessRefusal::UnauthorizedOwner
            | iroha_core::da::PinOwnerWitnessRefusal::UnauthorizedPinScopeOwner)
    )
}
/// [`pin_intent_fails_owner_rule`] against the committed World of `state`.
fn stored_pin_intent_fails_owner_rule(
    state: &iroha_core::state::State,
    intent: &DaPinIntent,
) -> bool {
    use iroha_core::state::{StorageReadOnly as _, WorldReadOnly as _};
    let view = state.view();
    let world = view.world();
    pin_intent_fails_owner_rule(
        intent,
        |account| world.accounts().get(account).is_some(),
        |account| world.account_controller(account).cloned(),
    )
}
#[allow(clippy::too_many_arguments)]
fn duplicate_da_ingest_response_from_artifacts(
    paid: Option<PaidStream>,
    app: &crate::AppState,
    telemetry: &MaybeTelemetry,
    lane_epoch: LaneEpoch,
    sequence: u64,
    artifacts: DuplicateDaArtifacts,
    finalized: bool,
    format: ResponseFormat,
) -> Result<Response, ResponseError> {
    if paid.is_none()
        && let Some(intent) = &artifacts.pin_intent
    {
        enqueue_da_candidate(app, &artifacts.commitment, intent.intent(), format)?;
    }
    record_da_receipt_metrics(
        telemetry,
        lane_epoch,
        sequence,
        &ReceiptInsertOutcome::Duplicate {
            path: artifacts.receipt_path,
        },
    );
    let pdp_header_value = pdp_commitment_header_value(&artifacts.pdp_commitment_bytes).map_err(
        |(status, message)| ResponseError::from(build_error_response(status, &message, format)),
    )?;
    let response = DaIngestResponse {
        status: if finalized {
            if paid.is_some() {
                "published"
            } else {
                "accepted"
            }
        } else {
            "pending_pin_authorization"
        },
        duplicate: true,
        receipt: Some(artifacts.receipt),
        pin_scope: Some(DaPinScopeProposalV1::new(
            artifacts.pin_scope,
            artifacts.commitment.pin_scope_digest(),
        )),
    };
    let mut http_response = utils::respond_with_format(&(response), format);
    if finalized {
        http_response.extensions_mut().insert(AcceptedDaIngest);
    }
    http_response.headers_mut().insert(
        HeaderName::from_static(HEADER_SORA_PDP_COMMITMENT),
        pdp_header_value,
    );
    Ok(with_status(http_response, StatusCode::ACCEPTED))
}
/// Public manifest reads: file reads, a complete decode and the chunk plan.
static MANIFEST_READ_LANE: BlockingLane = BlockingLane::new(4);
/// HTTP handler for `/v1/da/manifests/{ticket}`.
pub async fn handler_get_da_manifest(
    State(app): State<SharedAppState>,
    AxumPath(ticket_hex): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, ResponseError> {
    utils::negotiate_json_only_response(headers.get(axum::http::header::ACCEPT))
        .map_err(ResponseError::from)?;
    let format = ResponseFormat::Json;
    reject_emergency_fast_da_service(app.as_ref(), format)?;
    let ticket_bytes = match parse_storage_ticket_hex(ticket_hex.trim()) {
        Ok(bytes) => bytes,
        Err(message) => {
            return Err(ResponseError::from(build_error_response(
                StatusCode::BAD_REQUEST,
                &message,
                format,
            )));
        }
    };
    let ticket = StorageTicketId::new(ticket_bytes);
    MANIFEST_READ_LANE
        .run(move || da_manifest_response(&app.da_ingest.manifest_store_dir, &ticket, format))
        .await
        .map_err(|err| {
            ResponseError::from(build_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("DA manifest read failed: {err}"),
                format,
            ))
        })?
}
/// Read one stored manifest and describe it with its chunk plan and PDP commitment.
fn da_manifest_response(
    spool_dir: &Path,
    ticket: &StorageTicketId,
    format: ResponseFormat,
) -> Result<Response, ResponseError> {
    let manifest_artifact = match persistence::load_manifest_artifact_from_spool(spool_dir, ticket)
    {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(ResponseError::from(build_error_response(
                StatusCode::NOT_FOUND,
                "manifest not found for storage ticket",
                format,
            )));
        }
        Err(err) => {
            return Err(ResponseError::from(build_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("failed to read manifest from spool: {err}"),
                format,
            )));
        }
    };
    let manifest_bytes = manifest_artifact.bytes.as_slice();
    // Loading decoded and checked these bytes already.
    let manifest = &manifest_artifact.manifest;
    let plan = match build_plan_from_da_manifest(manifest) {
        Ok(plan) => plan,
        Err(err) => {
            return Err(ResponseError::from(build_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("failed to derive chunk plan from manifest: {err}"),
                format,
            )));
        }
    };
    let chunk_plan = match try_chunk_fetch_plan_to_json(&plan) {
        Ok(plan) => plan,
        Err(err) => {
            return Err(ResponseError::from(build_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("failed to derive chunk fetch specifications: {err}"),
                format,
            )));
        }
    };
    let manifest_json = match json::to_value(manifest) {
        Ok(value) => value,
        Err(err) => {
            return Err(ResponseError::from(build_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("failed to render manifest JSON: {err}"),
                format,
            )));
        }
    };
    let manifest_hash = BlobDigest::from_hash(blake3_hash(manifest_bytes));
    let body = iroha_torii_shared::da::DaManifestResponse {
        storage_ticket: hex::encode(ticket.as_bytes()),
        client_blob_id: hex::encode(manifest.client_blob_id.as_bytes()),
        blob_hash: hex::encode(manifest.blob_hash.as_bytes()),
        chunk_root: hex::encode(manifest.chunk_root.as_bytes()),
        manifest_hash: hex::encode(manifest_hash.as_bytes()),
        lane_id: manifest.lane_id.as_u32(),
        epoch: manifest.epoch,
        manifest_len: manifest_bytes.len() as u64,
        manifest_norito: BASE64.encode(manifest_bytes),
        manifest: manifest_json,
        chunk_plan,
    };
    let body = json::to_value(&body).map_err(|err| {
        ResponseError::from(build_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("failed to render manifest response: {err}"),
            format,
        ))
    })?;
    let response = utils::respond_value_with_format(&(body), format);
    attach_pdp_commitment_header_from_spool(
        spool_dir,
        &manifest_artifact,
        &manifest_hash,
        response,
        format,
    )
}

fn reject_emergency_fast_da_service(
    app: &crate::AppState,
    format: ResponseFormat,
) -> Result<(), ResponseError> {
    if app.kura.emergency_fast_startup_enabled() {
        return Err(ResponseError::from(build_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "DA ingest and manifest storage are unavailable during emergency Fast startup",
            format,
        )));
    }
    Ok(())
}
fn attach_pdp_commitment_header_from_spool(
    spool_dir: &Path,
    manifest_artifact: &persistence::LoadedManifestArtifact,
    manifest_hash: &BlobDigest,
    mut response: Response,
    format: ResponseFormat,
) -> Result<Response, ResponseError> {
    match persistence::load_pdp_commitment_for_manifest_artifact(
        spool_dir,
        manifest_artifact,
        manifest_hash,
    ) {
        Ok(commitment) => match pdp_commitment_header_value(&commitment) {
            Ok(value) => {
                response
                    .headers_mut()
                    .insert(HeaderName::from_static(HEADER_SORA_PDP_COMMITMENT), value);
            }
            Err((_, message)) => {
                return Err(ResponseError::from(build_error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("failed to encode PDP commitment header: {message}"),
                    format,
                )));
            }
        },
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => {
            return Err(ResponseError::from(build_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("failed to read PDP commitment from spool: {err}"),
                format,
            )));
        }
    }
    Ok(response)
}
fn normalize_payload(
    request: &DaIngestRequest,
) -> Result<CanonicalPayload<'_>, (StatusCode, String)> {
    iroha_torii_shared::da::payload::decode(
        request.compression,
        &request.payload,
        request.total_size,
    )
    .map(|bytes| CanonicalPayload { bytes })
    .map_err(|err| {
        let status = if matches!(err, iroha_torii_shared::da::payload::DecodeError::TooLarge) {
            StatusCode::PAYLOAD_TOO_LARGE
        } else {
            StatusCode::BAD_REQUEST
        };
        (status, err.to_string())
    })
}
fn parse_storage_ticket_hex(input: &str) -> Result<[u8; 32], String> {
    if input.is_empty() {
        return Err("storage ticket must be provided".into());
    }
    let trimmed = input.trim_start_matches("0x").trim_start_matches("0X");
    let bytes = hex::decode(trimmed)
        .map_err(|_| "storage ticket must be a 64-character hex string".to_owned())?;
    if bytes.len() != 32 {
        return Err(format!(
            "storage ticket must decode to 32 bytes (got {})",
            bytes.len()
        ));
    }
    let mut array = [0u8; 32];
    array.copy_from_slice(&bytes);
    Ok(array)
}
fn encode_pdp_commitment_bytes(
    commitment: &PdpCommitmentV1,
) -> Result<Vec<u8>, (StatusCode, String)> {
    norito::encode_canonical(commitment).map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to encode PDP commitment: {err}"),
        )
    })
}
fn pdp_commitment_header_value(bytes: &[u8]) -> Result<HeaderValue, (StatusCode, String)> {
    let encoded = BASE64.encode(bytes);
    HeaderValue::from_str(&encoded).map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to encode Sora-PDP-Commitment header: {err}"),
        )
    })
}
fn validate_request(
    request: &DaIngestRequest,
    canonical_payload: &[u8],
) -> Result<(), (StatusCode, &'static str)> {
    validate_request_shape(request)?;
    if request.total_size != canonical_payload.len() as u64 {
        return Err((
            StatusCode::BAD_REQUEST,
            "payload length does not match total_size",
        ));
    }
    if request.payload_hash != BlobDigest::from_hash(blake3_hash(canonical_payload)) {
        return Err((
            StatusCode::BAD_REQUEST,
            "canonical payload hash does not match payload_hash",
        ));
    }
    Ok(())
}
/// Check an off-chain principal's authorization signer against the committed
/// owner record. A single-key owner binds its signer directly.
fn is_controller_member(
    account: &AccountId,
    controller: Option<&iroha_data_model::account::AccountController>,
    signer: &iroha_crypto::PublicKey,
) -> bool {
    use iroha_data_model::account::AccountClass;
    match account.class() {
        AccountClass::SingleKey => account.bind_signer_key(signer).is_ok(),
        AccountClass::Multisig => controller
            .and_then(iroha_data_model::account::AccountController::multisig_policy)
            .is_some_and(|policy| policy.member_index(signer).is_some()),
        AccountClass::Protocol => false,
    }
}
/// Proof that [`verify_da_ingest_witnesses`] accepted a request's own witnesses, carrying the
/// exact authorization, signatures included, that it verified. Only it creates one, so manifest
/// preparation, pin-intent assembly and the retry checks take the verified authorization itself
/// and never verify the same signatures again.
#[derive(Clone, Debug)]
pub(super) struct DaIngestWitnessesVerified {
    authorization: iroha_data_model::da::ingest::DaIngestAuthorizationV1,
}
impl DaIngestWitnessesVerified {
    /// The authorization whose witnesses were verified.
    pub(super) fn authorization(&self) -> &iroha_data_model::da::ingest::DaIngestAuthorizationV1 {
        &self.authorization
    }
}
/// Proof that [`submitted_pin_scope_authorization`] verified a pin-scope witness set against one
/// paired record's digest, carrying that exact authorization and digest. Only it creates one.
#[derive(Debug)]
pub(super) struct PinScopeWitnessesVerified {
    authorization: DaPinScopeAuthorizationV1,
    commitment_digest: BlobDigest,
}
impl PinScopeWitnessesVerified {
    /// The paired commitment record's digest the witnesses were verified against.
    pub(super) fn commitment_digest(&self) -> &BlobDigest {
        &self.commitment_digest
    }
    /// The verified pin-scope authorization, by value.
    pub(super) fn into_authorization(self) -> DaPinScopeAuthorizationV1 {
        self.authorization
    }
}
/// The owner [`authenticate_da_ingest_request`] admitted and the proof that it verified the
/// request's witnesses.
#[derive(Debug)]
struct AuthenticatedDaIngest {
    owner: AccountId,
    witnesses: DaIngestWitnessesVerified,
}
/// Verify a DA ingest request's own witnesses: 401 when a witness is refused, 503 when this
/// node lacks the implementation one needs (a refused witness outranks it).
fn verify_da_ingest_witnesses(
    request: &DaIngestRequest,
) -> Result<DaIngestWitnessesVerified, (StatusCode, &'static str)> {
    let authorization = request.authorization();
    authorization.verify_canonical_signatures().map_err(|error| {
        da_witness_failure(
            &error,
            (
                StatusCode::UNAUTHORIZED,
                "DA ingest request signatures are invalid",
            ),
            "DA ingest request signatures cannot be verified: this node lacks the implementation they need",
        )
    })?;
    Ok(DaIngestWitnessesVerified { authorization })
}
/// A retry signs the scope of an already issued receipt. If this node cannot verify
/// the primary set, a bad signature for that exact scope still refuses the request.
/// This path can only return an error. No marker, assignment or pin is published.
fn da_ingest_witness_refusal(
    request: &DaIngestRequest,
    primary: (StatusCode, &'static str),
    issued: impl FnOnce() -> Option<DaCommitmentRecord>,
) -> (StatusCode, &'static str) {
    if primary.0 == StatusCode::SERVICE_UNAVAILABLE
        && !request.pin_scope_signatures.is_empty()
        && let Some(record) = issued()
        && let Ok(scope) = build_da_pin_scope(
            request,
            record.storage_ticket,
            BlobDigest::new(*record.manifest_hash.as_bytes()),
        )
        && let Err((StatusCode::UNAUTHORIZED, _)) =
            submitted_pin_scope_authorization(request, scope, &record.pin_scope_digest())
    {
        return (StatusCode::UNAUTHORIZED, INVALID_DA_PIN_SCOPE);
    }
    primary
}

const INVALID_DA_PIN_SCOPE: &str = "DA pin-scope signatures are invalid or non-canonical";

/// Authenticate a DA ingest request before anything is persisted: its network, its owner
/// against the authenticated principal, its witness sets against the authenticated witness and
/// against the owner's controller as Core judges it (`owner_registered`, `owner_controller`),
/// then its own signatures. Every refusal here is completed (4xx); only a missing verifier
/// answers 503.
fn authenticate_da_ingest_request<'record>(
    request: &DaIngestRequest,
    principal: &crate::app_auth::VerifiedCanonicalRequest,
    expected_network_id: &NetworkId,
    owner_registered: impl Fn(&AccountId) -> bool,
    owner_controller: impl FnOnce() -> Option<&'record iroha_data_model::account::AccountController>,
    issued: impl FnOnce() -> Option<DaCommitmentRecord>,
) -> Result<AuthenticatedDaIngest, (StatusCode, &'static str)> {
    if &request.network_id != expected_network_id {
        return Err((
            StatusCode::FORBIDDEN,
            "DA ingest request targets a different network",
        ));
    }
    if request.owner != principal.account {
        return Err((
            StatusCode::FORBIDDEN,
            "DA ingest quota owner does not match the authenticated account",
        ));
    }
    // DA authorizations are signed by the account's controller. An account with an off-chain
    // signing key authenticated this request with that key, which is never a controller member
    // and never signs a DA authorization, so its witness is the request's own controller
    // signatures instead of the authenticated signers.
    // Both witness sets use the same record. Neither the principal nor the request
    // can supply a policy missing from the committed World (sections 6.3 and 7.1).
    let controller = match request.owner.class() {
        iroha_data_model::account::AccountClass::Multisig => owner_controller().filter(|record| {
            record.multisig_policy().is_some() && request.owner.is_bound_to(record)
        }),
        _ => None,
    };
    let signing_key_principal = principal.offchain_signing_key;
    let mut account_witness: Vec<&iroha_crypto::PublicKey> = if signing_key_principal {
        request
            .signatures
            .iter()
            .map(|witness| &witness.signer)
            .collect()
    } else {
        principal.verified_signers.iter().collect()
    };
    let signer_is_authorized = |signer: &iroha_crypto::PublicKey| {
        if signing_key_principal {
            is_controller_member(&principal.account, controller, signer)
        } else {
            account_witness.contains(&signer)
        }
    };
    if request
        .signatures
        .iter()
        .any(|witness| !signer_is_authorized(&witness.signer))
    {
        return Err((
            StatusCode::FORBIDDEN,
            "DA ingest authorization includes a signer outside the authenticated account witness",
        ));
    }
    if !request.pin_scope_signatures.is_empty() {
        let scope_signers = request
            .pin_scope_signatures
            .iter()
            .map(|witness| &witness.signer)
            .collect::<Vec<_>>();
        account_witness.sort();
        if scope_signers != account_witness {
            return Err((
                StatusCode::FORBIDDEN,
                "DA pin-scope signers must exactly match the authenticated account witness",
            ));
        }
    }
    // Core refuses a pin whose witness sets do not satisfy the owner's rule
    // (`iroha_core::da::check_pin_owner_witnesses`) at every proposal, so Torii applies the same
    // rule, for every owner class, before it persists anything or verifies a signature: a
    // single-key owner needs exactly one witness that binds it, so an empty or repeated set is
    // refused here as Core refuses it, and a multisig owner needs distinct members reaching its
    // threshold on both sets, which an authorization signed by fewer members, or a signing-key
    // principal's sets, need not reach.
    iroha_core::da::check_pin_owner_witnesses(
        &request.owner,
        &request.signatures,
        (!request.pin_scope_signatures.is_empty())
            .then_some(request.pin_scope_signatures.as_slice()),
        owner_registered,
        |_| controller.cloned(),
    )
    .map_err(|refusal| {
        (
            StatusCode::FORBIDDEN,
            match refusal {
                iroha_core::da::PinOwnerWitnessRefusal::UnknownOwner => {
                    "DA ingest owner is not registered or has no recorded controller"
                }
                iroha_core::da::PinOwnerWitnessRefusal::UnauthorizedOwner => {
                    "DA ingest authorization witnesses do not satisfy the owner's controller"
                }
                iroha_core::da::PinOwnerWitnessRefusal::UnauthorizedPinScopeOwner => {
                    "DA pin-scope witnesses do not satisfy the owner's controller"
                }
            },
        )
    })?;
    let witnesses = verify_da_ingest_witnesses(request)
        .map_err(|error| da_ingest_witness_refusal(request, error, issued))?;
    if request
        .metadata
        .items
        .iter()
        .any(|entry| entry.key == META_DA_REGISTRY_OWNER)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "metadata entry `da.registry.owner` is retired; pin ownership comes from the authenticated account",
        ));
    }
    Ok(AuthenticatedDaIngest {
        owner: principal.account.clone(),
        witnesses,
    })
}
fn validate_request_shape(request: &DaIngestRequest) -> Result<(), (StatusCode, &'static str)> {
    if request.sequence == u64::MAX {
        return Err((
            StatusCode::BAD_REQUEST,
            "sequence must leave room for a monotonic successor",
        ));
    }
    if request.total_size == 0 {
        return Err((
            StatusCode::BAD_REQUEST,
            "total_size must contain at least one byte",
        ));
    }
    if request.total_size > MAX_CANONICAL_PAYLOAD_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "total_size exceeds the 64 MiB DA ingest limit",
        ));
    }
    if request.chunk_size == 0 || !request.chunk_size.is_power_of_two() {
        return Err((
            StatusCode::BAD_REQUEST,
            "chunk_size must be a non-zero power of two",
        ));
    }
    if request.chunk_size < MIN_CHUNK_SIZE_BYTES {
        return Err((
            StatusCode::BAD_REQUEST,
            "chunk_size is below the supported 1 KiB minimum",
        ));
    }
    if request.chunk_size > MAX_CHUNK_SIZE_BYTES {
        return Err((
            StatusCode::BAD_REQUEST,
            "chunk_size exceeds supported maximum (2 MiB)",
        ));
    }
    let profile = request.erasure_profile;
    if profile.data_shards == 0 {
        return Err((
            StatusCode::BAD_REQUEST,
            "erasure profile must include at least one data shard",
        ));
    }
    if profile.data_shards > MAX_DATA_SHARDS {
        return Err((
            StatusCode::BAD_REQUEST,
            "erasure profile exceeds the 64 data-shard limit",
        ));
    }
    if profile.parity_shards < 2 {
        return Err((
            StatusCode::BAD_REQUEST,
            "erasure profile requires at least 2 parity shards",
        ));
    }
    if profile.parity_shards > MAX_PARITY_SHARDS {
        return Err((
            StatusCode::BAD_REQUEST,
            "erasure profile exceeds the 64 parity-shard limit",
        ));
    }
    if profile.row_parity_stripes > MAX_ROW_PARITY_STRIPES {
        return Err((
            StatusCode::BAD_REQUEST,
            "erasure profile exceeds the 64 row-parity-stripe limit",
        ));
    }
    let chunk_size = u64::from(request.chunk_size);
    let data_chunk_count_u64 = request.total_size.div_ceil(chunk_size);
    let data_chunk_count = usize::try_from(data_chunk_count_u64).map_err(|_| {
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            "DA source chunk count exceeds this host's address space",
        )
    })?;
    if data_chunk_count > MAX_DATA_CHUNKS {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "DA manifest exceeds the 1024 source-chunk limit",
        ));
    }
    let stripes = data_chunk_count.div_ceil(usize::from(profile.data_shards));
    if profile.row_parity_stripes > 0 && stripes > MAX_ROW_PARITY_SOURCE_STRIPES {
        return Err((
            StatusCode::BAD_REQUEST,
            "row parity exceeds the 64 source-stripe computation limit",
        ));
    }
    let chunk_size_usize = usize::try_from(request.chunk_size).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "chunk_size exceeds this host's address space",
        )
    })?;
    validate_erasure_work_budget(
        data_chunk_count,
        chunk_size_usize,
        usize::from(profile.data_shards),
        usize::from(profile.parity_shards),
        usize::from(profile.row_parity_stripes),
    )
    .map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    if request.blob_class == BlobClass::TaikaiSegment {
        let (data, parity) = (
            usize::from(profile.data_shards),
            usize::from(profile.parity_shards),
        );
        let shards = data_chunk_count
            + stripes * parity
            + (data + parity) * usize::from(profile.row_parity_stripes);
        if shards > MAX_FRAGMENT_SHARDS {
            return Err((
                StatusCode::BAD_REQUEST,
                "a Taikai segment exceeds the 1024 shard limit; use a larger chunk_size or less parity",
            ));
        }
    }
    Ok(())
}
/// Shards of one paid media fragment. Each of them is a synced file, and anyone can open a
/// stream, so a fragment of tiny shards must not occupy the ingest worker for minutes.
const MAX_FRAGMENT_SHARDS: usize = 1024;
fn lane_proof_scheme(
    nexus: &ConfigNexus,
    lane_id: LaneId,
    block_height: u64,
) -> Result<DaProofScheme, (StatusCode, String)> {
    iroha_core::da::active_lane_proof_policy_at_height(nexus, lane_id, block_height)
        .map(|policy| policy.proof_scheme)
        .map_err(|_| {
            (
                StatusCode::BAD_REQUEST,
                format!(
                    "lane {} not present in active lane catalog",
                    lane_id.as_u32()
                ),
            )
        })
}
fn manifest_fingerprint(
    manifest: &DaManifestV1,
) -> Result<ReplayFingerprint, (StatusCode, String)> {
    let encoded = to_bytes(manifest).map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to encode DA manifest for fingerprint: {err}"),
        )
    })?;
    Ok(ReplayFingerprint::from_hash(blake3_hash(&encoded)))
}
#[allow(clippy::too_many_arguments)]
fn build_receipt(
    signer: &KeyPair,
    request: &DaIngestRequest,
    queued_at: u64,
    blob_hash: BlobDigest,
    chunk_root: BlobDigest,
    manifest_hash: BlobDigest,
    storage_ticket: StorageTicketId,
    pdp_commitment: Vec<u8>,
    rent_quote: DaRentQuote,
    stripe_layout: DaStripeLayout,
    retention_policy: RetentionPolicy,
) -> Result<DaIngestReceipt, (StatusCode, String)> {
    let mut receipt = DaIngestReceipt {
        client_blob_id: request.client_blob_id,
        lane_id: request.lane_id,
        epoch: request.epoch,
        blob_hash,
        chunk_root,
        manifest_hash,
        storage_ticket,
        pdp_commitment: Some(pdp_commitment),
        stripe_layout,
        queued_at_unix: queued_at,
        retention_policy,
        rent_quote,
        operator_signature: DaIngestReceipt::signature_placeholder(),
    };
    let unsigned_bytes = receipt
        .operator_signing_bytes(request.sequence)
        .map_err(|err| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to encode DA ingest receipt for signing: {err}"),
            )
        })?;
    receipt.operator_signature = Signature::try_new(signer.private_key(), &unsigned_bytes)
        .map_err(|err| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to sign DA ingest receipt: {err}"),
            )
        })?;
    Ok(receipt)
}
fn stripe_layout_from_manifest(manifest: &DaManifestV1) -> DaStripeLayout {
    DaStripeLayout {
        total_stripes: manifest.total_stripes,
        shards_per_stripe: manifest.shards_per_stripe,
        row_parity_stripes: manifest.erasure_profile.row_parity_stripes,
    }
}
use sorafs_car::da_commitments::manifest_stripe_layout_fields;
fn try_build_chunk_store(
    request: &DaIngestRequest,
    canonical_payload: &[u8],
) -> Result<ChunkStore, (StatusCode, String)> {
    let mut store = ChunkStore::with_profile(chunk_profile_for_request(request.chunk_size));
    store.ingest_bytes(canonical_payload).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            format!("failed to chunk canonical DA payload: {error}"),
        )
    })?;
    Ok(store)
}
#[cfg(test)]
fn build_chunk_store(request: &DaIngestRequest, canonical_payload: &[u8]) -> ChunkStore {
    try_build_chunk_store(request, canonical_payload).expect("test DA payload must be ingestible")
}
fn encrypt_governance_metadata(
    metadata: &ExtraMetadata,
    key: Option<&[u8; 32]>,
    key_label: Option<&str>,
) -> Result<ExtraMetadata, (StatusCode, String)> {
    if metadata.items.is_empty() {
        return Ok(metadata.clone());
    }
    let mut encryptor: Option<SymmetricEncryptor<ChaCha20Poly1305>> = None;
    let mut processed = Vec::with_capacity(metadata.items.len());
    for entry in &metadata.items {
        let mut entry = entry.clone();
        match entry.visibility {
            MetadataVisibility::Public => {
                if entry.encryption != MetadataEncryption::None {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        format!(
                            "metadata entry `{}` is public but declares encryption {:?}",
                            entry.key, entry.encryption
                        ),
                    ));
                }
            }
            MetadataVisibility::GovernanceOnly => {
                let key_bytes = key.ok_or_else(|| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Torii governance metadata encryption key is not configured".into(),
                    )
                })?;
                let expected_label = key_label;
                if encryptor.is_none() {
                    let enc = SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(key_bytes)
                        .map_err(|err| {
                            (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                format!(
                                    "failed to initialise governance metadata encryptor: {err}"
                                ),
                            )
                        })?;
                    encryptor = Some(enc);
                }
                let Some(encryptor) = encryptor.as_ref() else {
                    return Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Torii governance metadata encryptor was not initialised".into(),
                    ));
                };
                match entry.encryption {
                    MetadataEncryption::None => {
                        let ciphertext = encryptor
                            .encrypt_easy(entry.key.as_bytes(), &entry.value)
                            .map_err(|err| {
                                (
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    format!(
                                        "failed to encrypt governance metadata entry `{}`: {err}",
                                        entry.key
                                    ),
                                )
                            })?;
                        entry.value = ciphertext;
                        entry.encryption = MetadataEncryption::chacha20poly1305_with_label(
                            expected_label.map(ToOwned::to_owned),
                        );
                    }
                    MetadataEncryption::ChaCha20Poly1305(ref envelope) => {
                        if let Some(label) = expected_label {
                            match envelope.key_label.as_deref() {
                                Some(observed) if observed == label => {}
                                Some(other) => {
                                    return Err((
                                        StatusCode::BAD_REQUEST,
                                        format!(
                                            "governance metadata entry `{}` encrypted with unexpected key `{other}` (expected `{label}`)",
                                            entry.key
                                        ),
                                    ));
                                }
                                None => {
                                    return Err((
                                        StatusCode::BAD_REQUEST,
                                        format!(
                                            "governance metadata entry `{}` missing key label (expected `{label}`)",
                                            entry.key
                                        ),
                                    ));
                                }
                            }
                        }
                        encryptor
                            .decrypt_easy(entry.key.as_bytes(), &entry.value)
                            .map_err(|_| {
                                (
                                    StatusCode::BAD_REQUEST,
                                    format!(
                                        "governance metadata entry `{}` has invalid ciphertext",
                                        entry.key
                                    ),
                                )
                            })?;
                    }
                }
            }
        }
        processed.push(entry);
    }
    Ok(ExtraMetadata { items: processed })
}
#[cfg(feature = "ipa-commitment")]
pub use sorafs_car::da_commitments::ipa_commitment_from_chunks;
#[cfg(not(feature = "ipa-commitment"))]
pub fn ipa_commitment_from_chunks(
    _commitments: &[ChunkCommitment],
) -> Result<BlobDigest, (StatusCode, String)> {
    Err((
        StatusCode::SERVICE_UNAVAILABLE,
        "IPA commitments require the `ipa-commitment` feature".to_owned(),
    ))
}
#[cfg(test)]
use sorafs_car::da_commitments::ipa_params_len_for_commitment_count;
fn compute_pdp_commitment(
    manifest_digest: &BlobDigest,
    manifest: &DaManifestV1,
    chunk_store: &ChunkStore,
    sealed_at_unix: u64,
) -> Result<PdpCommitmentV1, (StatusCode, String)> {
    sorafs_car::da_payload::pdp_commitment(
        chunk_store,
        *manifest_digest.as_bytes(),
        compute_sample_window(manifest.total_size),
        sealed_at_unix,
    )
    .map_err(|err| (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))
}
#[derive(Debug)]
/// Manifest data captured during DA ingest for downstream spool writers.
pub(crate) struct ManifestArtifacts {
    pub(super) manifest: DaManifestV1,
    pub(super) encoded: Vec<u8>,
    pub(super) manifest_hash: BlobDigest,
    pub(super) blob_hash: BlobDigest,
    pub(super) chunk_root: BlobDigest,
    pub(super) storage_ticket: StorageTicketId,
    pub(super) fingerprint: ReplayFingerprint,
    pub(super) rent_gib: u64,
    pub(super) rent_months: u32,
}
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn resolve_manifest(
    request: &DaIngestRequest,
    chunk_store: &ChunkStore,
    canonical_payload: &[u8],
    metadata: &ExtraMetadata,
    enforced_retention: &RetentionPolicy,
    queued_at_unix: u64,
    rent_policy: &DaRentPolicyV1,
) -> Result<ManifestArtifacts, (StatusCode, String)> {
    resolve_manifest_with_observer(
        request,
        chunk_store,
        canonical_payload,
        metadata,
        enforced_retention,
        queued_at_unix,
        rent_policy,
        None,
    )
}
#[allow(clippy::too_many_arguments)]
fn resolve_manifest_with_observer(
    request: &DaIngestRequest,
    chunk_store: &ChunkStore,
    canonical_payload: &[u8],
    metadata: &ExtraMetadata,
    enforced_retention: &RetentionPolicy,
    queued_at_unix: u64,
    rent_policy: &DaRentPolicyV1,
    chunking_observer: Option<&dyn Fn(Duration)>,
) -> Result<ManifestArtifacts, (StatusCode, String)> {
    let blob_hash = BlobDigest::from_hash(*chunk_store.payload_digest());
    let chunk_root = BlobDigest::new(*chunk_store.por_tree().root());
    let (total_stripes_full, shards_per_stripe) =
        manifest_stripe_layout_fields(chunk_store.chunks().len(), &request.erasure_profile)?;
    let chunking_started = Instant::now();
    let chunk_commitments = build_chunk_commitments(request, chunk_store, canonical_payload)?;
    if let Some(observer) = chunking_observer {
        observer(chunking_started.elapsed());
    }
    let (rent_gib, rent_months) = rent_usage_from_request(request.total_size, enforced_retention)?;
    let rent_quote = if request.blob_class == BlobClass::TaikaiSegment {
        taikai::media_rent(rent_policy, request.total_size, enforced_retention)
    } else {
        rent_policy.quote(rent_gib, rent_months)
    }
    .map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to compute DA rent quote: {err}"),
        )
    })?;
    let (manifest_template, supplied_taikai_issued_at_unix) = if let Some(bytes) =
        &request.norito_manifest
    {
        let manifest = DaManifestV1::decode_canonical(bytes).map_err(|err| {
            warn!(?err, "failed to decode DA manifest");
            (
                StatusCode::BAD_REQUEST,
                format!("failed to decode DA manifest: {err}"),
            )
        })?;
        let supplied_taikai_issued_at_unix = matches!(request.blob_class, BlobClass::TaikaiSegment)
            .then_some(manifest.issued_at_unix);
        if supplied_taikai_issued_at_unix == Some(0) {
            return Err((
                StatusCode::BAD_REQUEST,
                "caller-supplied Taikai manifest issued_at_unix must be greater than zero"
                    .to_owned(),
            ));
        }
        // Retention starts at the later of both times and storage is reclaimed only after it, so
        // a time from the far future would hold this node's source budget for good.
        if supplied_taikai_issued_at_unix
            .is_some_and(|issued| issued > queued_at_unix.saturating_add(ISSUE_TIME_SKEW_SECS))
        {
            return Err((
                StatusCode::BAD_REQUEST,
                "caller-supplied Taikai manifest issued_at_unix is in the future".to_owned(),
            ));
        }
        let expected_ipa = ipa_commitment_from_chunks(&chunk_commitments)?;
        let ipa_commitment = if manifest.ipa_commitment.is_zero() {
            expected_ipa
        } else if manifest.ipa_commitment == expected_ipa {
            manifest.ipa_commitment
        } else {
            return Err((
                StatusCode::BAD_REQUEST,
                "manifest ipa_commitment does not match computed value".into(),
            ));
        };
        verify_manifest_against_request(
            request,
            &manifest,
            enforced_retention,
            metadata,
            &chunk_commitments,
            blob_hash,
            chunk_root,
            &rent_quote,
        )?;
        (
            DaManifestV1 {
                version: manifest.version,
                storage_ticket: StorageTicketId::default(),
                total_stripes: total_stripes_full,
                shards_per_stripe,
                metadata: metadata.clone(),
                rent_quote,
                ipa_commitment,
                issued_at_unix: 0,
                ..manifest
            },
            supplied_taikai_issued_at_unix,
        )
    } else {
        let ipa_commitment = ipa_commitment_from_chunks(&chunk_commitments)?;
        (
            DaManifestV1 {
                version: DaManifestV1::VERSION,
                client_blob_id: request.client_blob_id,
                lane_id: request.lane_id,
                epoch: request.epoch,
                blob_class: request.blob_class,
                codec: request.codec.clone(),
                blob_hash,
                chunk_root,
                storage_ticket: StorageTicketId::default(),
                total_size: request.total_size,
                chunk_size: request.chunk_size,
                total_stripes: total_stripes_full,
                shards_per_stripe,
                erasure_profile: request.erasure_profile,
                retention_policy: enforced_retention.clone(),
                rent_quote,
                chunks: chunk_commitments.clone(),
                ipa_commitment,
                metadata: metadata.clone(),
                issued_at_unix: 0,
            },
            None,
        )
    };
    let fingerprint = manifest_fingerprint(&manifest_template)?;
    let storage_ticket = StorageTicketId::new(*fingerprint.as_bytes());
    let manifest = DaManifestV1 {
        storage_ticket,
        issued_at_unix: supplied_taikai_issued_at_unix.unwrap_or(queued_at_unix),
        ..manifest_template
    };
    let encoded =
        to_bytes(&manifest).map_err(|err| (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    let manifest_hash = BlobDigest::from_hash(blake3_hash(&encoded));
    Ok(ManifestArtifacts {
        manifest,
        encoded,
        manifest_hash,
        blob_hash,
        chunk_root,
        storage_ticket,
        fingerprint,
        rent_gib,
        rent_months,
    })
}
/// Offer a producer-authorized archival pin to Core. A completed refusal releases
/// the stored pin. A transient queue failure keeps it for the next attempt.
fn enqueue_da_candidate(
    app: &crate::AppState,
    commitment: &DaCommitmentRecord,
    intent: &DaPinIntent,
    format: ResponseFormat,
) -> Result<(), ResponseError> {
    app.state
        .enqueue_da_proposal_candidate(commitment, intent)
        .map_err(|error| {
            let (status, message) =
                da_candidate_offer_failure(&app.da_ingest.manifest_store_dir, intent, &error);
            ResponseError::from(build_error_response(status, &message, format))
        })
}
/// The response to a failed queue offer, releasing the stored pin intent of a candidate Core
/// refused with a completed verdict. A release that fails answers 503 instead of reporting the
/// intent released: the candidate stays refused, and a retry that reads the stored intent is
/// refused again and releases it again.
fn da_candidate_offer_failure(
    spool_dir: &Path,
    intent: &DaPinIntent,
    error: &std::io::Error,
) -> (StatusCode, String) {
    if !iroha_core::da::is_refused_da_candidate(error) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("failed to queue the authorized DA receipt for inclusion: {error}"),
        );
    }
    if let Err(release_error) = persistence::release_da_pin_intent(spool_dir, intent) {
        warn!(
            %release_error,
            lane = intent.lane_id.as_u32(),
            epoch = intent.epoch,
            sequence = intent.sequence,
            "failed to release a DA pin intent Core refused"
        );
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "the DA candidate was refused, but its stored pin intent could not be released yet; retry to release it: {error}"
            ),
        );
    }
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        format!("the DA candidate was refused and will not be offered again: {error}"),
    )
}

fn record_da_rent_quote_metrics(
    telemetry: &MaybeTelemetry,
    cluster_label: &str,
    storage_class: StorageClass,
    rent_gib: u64,
    rent_months: u32,
    rent_quote: &DaRentQuote,
) {
    if !telemetry.is_enabled() {
        return;
    }
    let months_u64 = u64::from(rent_months);
    let gib_months = rent_gib.saturating_mul(months_u64);
    let storage_label = storage_class_label(storage_class);
    telemetry.with_metrics(|handle| {
        handle.record_da_rent_quote(cluster_label, storage_label, gib_months, rent_quote);
    });
}
fn record_da_chunking_metrics(telemetry: &MaybeTelemetry, elapsed: Duration) {
    if !telemetry.is_enabled() {
        return;
    }
    telemetry.with_metrics(|handle| {
        handle.observe_da_chunking_seconds(elapsed.as_secs_f64());
    });
}
fn record_da_receipt_metrics(
    telemetry: &MaybeTelemetry,
    lane_epoch: LaneEpoch,
    sequence: u64,
    outcome: &ReceiptInsertOutcome,
) {
    if !telemetry.is_enabled() {
        return;
    }
    let (outcome_label, cursor_advanced) = match outcome {
        ReceiptInsertOutcome::Stored { cursor_advanced } => ("stored", *cursor_advanced),
        ReceiptInsertOutcome::Duplicate { .. } => ("duplicate", false),
        ReceiptInsertOutcome::DuplicateFingerprintConflict { .. } => {
            ("duplicate_fingerprint_conflict", false)
        }
        ReceiptInsertOutcome::ReceiptConflict { .. } => ("receipt_conflict", false),
        ReceiptInsertOutcome::ManifestConflict { .. } => ("manifest_conflict", false),
        ReceiptInsertOutcome::StaleSequence { .. } => ("stale_sequence", false),
        ReceiptInsertOutcome::SequenceGap { .. } => ("sequence_gap", false),
    };
    telemetry.with_metrics(|handle| {
        handle.record_da_receipt_outcome(
            lane_epoch.lane_id.as_u32(),
            lane_epoch.epoch,
            sequence,
            outcome_label,
            cursor_advanced,
        );
    });
}
fn record_da_receipt_error_metrics(
    telemetry: &MaybeTelemetry,
    lane_epoch: LaneEpoch,
    sequence: u64,
) {
    if !telemetry.is_enabled() {
        return;
    }
    telemetry.with_metrics(|handle| {
        handle.record_da_receipt_outcome(
            lane_epoch.lane_id.as_u32(),
            lane_epoch.epoch,
            sequence,
            "error",
            false,
        );
    });
}
async fn flush_da_spool_batch(app: &crate::AppState, batch: DaSpoolBatch) -> DaSpoolBatchReport {
    if let Some(spooler) = app.da_spooler.as_ref() {
        spooler.submit(batch).await
    } else {
        batch.execute_sync()
    }
}
/// The answer for a fragment that could not be published. The same request can finish it later.
fn publication_failure(error: &std::io::Error) -> (StatusCode, String) {
    (
        if error.kind() == ErrorKind::AlreadyExists {
            StatusCode::CONFLICT
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        format!("failed to publish Taikai segment: {error}"),
    )
}
fn log_da_spool_failures(report: &DaSpoolBatchReport) {
    for action in report.actions() {
        if let Some(DaSpoolActionOutput::Refused(status, reason)) = action.output() {
            warn!(kind = action.kind(), %status, reason, "DA spool action refused the request");
        }
        if let Some(error) = action.error() {
            error!(
                kind = action.kind(),
                outcome = action.outcome_label(),
                error,
                "DA spool action failed"
            );
        }
    }
}
fn da_spool_rejection_response(
    report: &DaSpoolBatchReport,
    format: ResponseFormat,
) -> Option<Response> {
    for action in report.actions() {
        if let Some(error) = action.error() {
            let message = format!("DA spool action `{}` failed: {error}", action.kind());
            return Some(build_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &message,
                format,
            ));
        }
        if let Some(DaSpoolActionOutput::Refused(status, message)) = action.output() {
            return Some(build_error_response(*status, message, format));
        }
    }
    let mut saw_receipt_log = false;
    for action in report.actions() {
        let Some(DaSpoolActionOutput::ReceiptOutcome(outcome)) = action.output() else {
            continue;
        };
        saw_receipt_log = true;
        match outcome {
            ReceiptInsertOutcome::Stored { .. } | ReceiptInsertOutcome::Duplicate { .. } => {}
            ReceiptInsertOutcome::DuplicateFingerprintConflict { .. } => {
                return Some(build_error_response(
                    StatusCode::CONFLICT,
                    "duplicate receipt replay fingerprint does not match the persisted receipt",
                    format,
                ));
            }
            ReceiptInsertOutcome::ReceiptConflict { .. } => {
                return Some(build_error_response(
                    StatusCode::CONFLICT,
                    "receipt sequence already used for different receipt evidence",
                    format,
                ));
            }
            ReceiptInsertOutcome::ManifestConflict { .. } => {
                return Some(build_error_response(
                    StatusCode::CONFLICT,
                    "receipt sequence already used for a different manifest",
                    format,
                ));
            }
            ReceiptInsertOutcome::StaleSequence { highest } => {
                let message = format!(
                    "sequence is stale relative to persisted DA receipts; highest stored sequence is {highest}"
                );
                return Some(build_error_response(StatusCode::CONFLICT, &message, format));
            }
            ReceiptInsertOutcome::SequenceGap {
                expected_next,
                observed,
            } => {
                let message = format!(
                    "receipt sequence {observed} skips required next DA receipt sequence {expected_next}"
                );
                return Some(build_error_response(StatusCode::CONFLICT, &message, format));
            }
        }
    }
    if !saw_receipt_log {
        return Some(build_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DA receipt log did not report an outcome",
            format,
        ));
    }
    None
}
#[cfg(test)]
fn build_da_pin_intent(
    request: &DaIngestRequest,
    scope_authorization: DaPinScopeAuthorizationV1,
) -> DaPinIntent {
    DaPinIntent::new(request.authorization(), scope_authorization)
}
fn build_da_pin_scope(
    request: &DaIngestRequest,
    storage_ticket: StorageTicketId,
    manifest_hash: BlobDigest,
) -> Result<DaPinScopeV1, (StatusCode, String)> {
    let alias = request
        .metadata
        .registry_alias()
        .map_err(|err| {
            (
                StatusCode::BAD_REQUEST,
                format!("invalid DA metadata `da.registry.alias`: {err}"),
            )
        })?
        .map(str::to_owned);
    Ok(DaPinScopeV1::new(
        &request.authorization(),
        storage_ticket,
        ManifestDigest::new(*manifest_hash.as_bytes()),
        alias,
    ))
}
/// Project the producer's retry witnesses onto the scope and verify them, once, against the
/// digest of the paired commitment record that Torii proposed. The proof carries the verified
/// authorization and that digest.
fn submitted_pin_scope_authorization(
    request: &DaIngestRequest,
    scope: DaPinScopeV1,
    commitment_digest: &BlobDigest,
) -> Result<Option<PinScopeWitnessesVerified>, (StatusCode, String)> {
    if request.pin_scope_signatures.is_empty() {
        return Ok(None);
    }
    let authorization = request.pin_scope_authorization(scope);
    authorization.verify_canonical_signatures(commitment_digest).map_err(|error| {
            let (status, message) = da_witness_failure(
                &error,
                (
                    StatusCode::UNAUTHORIZED,
                    INVALID_DA_PIN_SCOPE,
                ),
                "DA pin-scope signatures cannot be verified: this node lacks the implementation they need",
            );
            (status, message.to_owned())
        })?;
    Ok(Some(PinScopeWitnessesVerified {
        authorization,
        commitment_digest: *commitment_digest,
    }))
}
/// Project a refused DA witness set onto a response. A missing implementation is this
/// node's local refusal, never a verdict on the witnesses (a fully built node judges the same
/// bytes), so it answers 503 with `unavailable` instead of the refusal's status and message.
fn da_witness_failure(
    error: &iroha_crypto::Error,
    refused: (StatusCode, &'static str),
    unavailable: &'static str,
) -> (StatusCode, &'static str) {
    match error {
        iroha_crypto::Error::UnsupportedImplementation(_) => {
            (StatusCode::SERVICE_UNAVAILABLE, unavailable)
        }
        _ => refused,
    }
}
/// The status for a durable pin-intent failure: a missing witness implementation defers
/// (503); any other failure answers `otherwise`.
fn pin_intent_failure_status(error: &std::io::Error, otherwise: StatusCode) -> StatusCode {
    if persistence::witness_implementation_unavailable(error).is_some() {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        otherwise
    }
}
#[allow(clippy::too_many_arguments)]
fn verify_manifest_against_request(
    request: &DaIngestRequest,
    manifest: &DaManifestV1,
    expected_retention: &RetentionPolicy,
    expected_metadata: &ExtraMetadata,
    computed_chunks: &[ChunkCommitment],
    blob_hash: BlobDigest,
    chunk_root: BlobDigest,
    expected_rent: &DaRentQuote,
) -> Result<(), (StatusCode, String)> {
    if manifest.version != DaManifestV1::VERSION {
        return Err((
            StatusCode::BAD_REQUEST,
            format!(
                "unsupported manifest version {}; expected {}",
                manifest.version,
                DaManifestV1::VERSION
            ),
        ));
    }
    if manifest.client_blob_id != request.client_blob_id {
        return Err((
            StatusCode::BAD_REQUEST,
            "manifest client_blob_id does not match ingest request".into(),
        ));
    }
    if manifest.lane_id != request.lane_id || manifest.epoch != request.epoch {
        return Err((
            StatusCode::BAD_REQUEST,
            "manifest lane/epoch do not match ingest request".into(),
        ));
    }
    if manifest.blob_class != request.blob_class || manifest.codec != request.codec {
        return Err((
            StatusCode::BAD_REQUEST,
            "manifest blob classification does not match ingest request".into(),
        ));
    }
    if manifest.total_size != request.total_size || manifest.chunk_size != request.chunk_size {
        return Err((
            StatusCode::BAD_REQUEST,
            "manifest total_size or chunk_size does not match ingest request".into(),
        ));
    }
    if manifest.erasure_profile != request.erasure_profile {
        return Err((
            StatusCode::BAD_REQUEST,
            "manifest erasure profile does not match ingest request".into(),
        ));
    }
    if manifest.retention_policy != *expected_retention {
        return Err((
            StatusCode::BAD_REQUEST,
            "manifest retention policy does not match ingest request".into(),
        ));
    }
    if manifest.metadata != *expected_metadata {
        return Err((
            StatusCode::BAD_REQUEST,
            "manifest metadata does not match ingest request".into(),
        ));
    }
    if manifest.rent_quote != *expected_rent {
        return Err((
            StatusCode::BAD_REQUEST,
            "manifest rent quote does not match configured policy".into(),
        ));
    }
    if manifest.blob_hash != blob_hash {
        return Err((
            StatusCode::BAD_REQUEST,
            "manifest blob_hash does not match canonical payload digest".into(),
        ));
    }
    if manifest.chunk_root != chunk_root {
        return Err((
            StatusCode::BAD_REQUEST,
            "manifest chunk_root does not match recomputed chunk root".into(),
        ));
    }
    if manifest.chunks.len() != computed_chunks.len() {
        return Err((
            StatusCode::BAD_REQUEST,
            "manifest chunk count does not match chunker output".into(),
        ));
    }
    if manifest.blob_class == BlobClass::TaikaiSegment {
        taikai::validate_da_proof_tier(expected_metadata, manifest.retention_policy.storage_class)?;
    }
    for (expected, actual) in computed_chunks.iter().zip(manifest.chunks.iter()) {
        if expected.index != actual.index
            || expected.offset != actual.offset
            || expected.length != actual.length
            || expected.commitment != actual.commitment
        {
            return Err((
                StatusCode::BAD_REQUEST,
                format!(
                    "manifest chunk commitment mismatch at index {}",
                    expected.index
                ),
            ));
        }
        if expected.parity != actual.parity {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("manifest parity flag mismatch at index {}", expected.index),
            ));
        }
        if expected.role != actual.role {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("manifest role mismatch at index {}", expected.index),
            ));
        }
        if expected.group_id != actual.group_id {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("manifest group_id mismatch at index {}", expected.index),
            ));
        }
    }
    Ok(())
}
fn build_error_response(status: StatusCode, message: &str, format: ResponseFormat) -> Response {
    let payload =
        iroha_torii_shared::ErrorEnvelope::new(error_code_for_status(status), message.to_owned());
    utils::respond_with_status_and_format(status, &(payload), format)
}
fn error_code_for_status(status: StatusCode) -> &'static str {
    match status {
        StatusCode::BAD_REQUEST => "bad_request",
        StatusCode::UNAUTHORIZED => "unauthorized",
        StatusCode::FORBIDDEN => "forbidden",
        StatusCode::NOT_FOUND => "not_found",
        StatusCode::CONFLICT => "conflict",
        StatusCode::PAYLOAD_TOO_LARGE => "payload_too_large",
        StatusCode::UNSUPPORTED_MEDIA_TYPE => "unsupported_media_type",
        StatusCode::TOO_EARLY => "too_early",
        StatusCode::TOO_MANY_REQUESTS => "too_many_requests",
        StatusCode::SERVICE_UNAVAILABLE => "service_unavailable",
        _ if status.is_client_error() => "client_error",
        _ if status.is_server_error() => "server_error",
        _ => "error",
    }
}
fn ceil_div_u64(value: u64, divisor: u64) -> u64 {
    if divisor == 0 {
        return 0;
    }
    if value == 0 {
        return 0;
    }
    value.div_ceil(divisor)
}
fn rent_usage_from_request(
    total_size: u64,
    retention: &RetentionPolicy,
) -> Result<(u64, u32), (StatusCode, String)> {
    let adjusted_size = total_size.max(1);
    let gib = ceil_div_u64(adjusted_size, BYTES_PER_GIB).max(1);
    let retention_secs = retention
        .hot_retention_secs
        .max(retention.cold_retention_secs)
        .max(1);
    let months_u64 = ceil_div_u64(retention_secs, SECS_PER_MONTH).max(1);
    let months_u32 = u32::try_from(months_u64).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "retention period exceeds supported rent quote month range".to_string(),
        )
    })?;
    Ok((gib, months_u32))
}
#[derive(Clone, Copy)]
struct AcceptedDaIngest;

fn with_status(mut response: Response, status: StatusCode) -> Response {
    *response.status_mut() = status;
    response
}
#[derive(JsonSerialize, norito::derive::NoritoSerialize, norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii::da::ingest::DaIngestResponse")]
struct DaIngestResponse {
    status: &'static str,
    duplicate: bool,
    receipt: Option<DaIngestReceipt>,
    pin_scope: Option<DaPinScopeProposalV1>,
}
#[cfg(test)]
#[path = "tests.rs"]
pub(super) mod tests;
