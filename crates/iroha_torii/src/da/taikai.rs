//! Taikai ingest helpers and anchor integration for DA.

#![allow(clippy::redundant_pub_crate)]
use super::{ingest::ManifestArtifacts, persistence::DaReceiptLog, storage_class_label};
pub(crate) mod stream;
pub(crate) mod window;
use crate::routing::MaybeTelemetry;
use async_trait::async_trait;
use axum::http::StatusCode;
use blake3::{Hasher as Blake3Hasher, hash as blake3_hash};
use iroha_config::parameters::actual::DaTaikaiAnchor;
use iroha_core::da::{LaneEpoch, ReplayFingerprint};
use iroha_data_model::{
    account::AccountId,
    da::prelude::*,
    sorafs::pin_registry::StorageClass,
    taikai::{
        TaikaiAliasBinding, TaikaiAnchorReceiptV1, TaikaiAvailabilityClass, TaikaiIngestPointer,
        TaikaiRenditionRouteV1, TaikaiRoutingManifestV1, TaikaiSegmentEnvelopeV1,
        TaikaiSegmentSigningBodyV1, TaikaiSegmentSigningManifestV1, TaikaiSegmentWindow,
        is_canonical_taikai_anchor_base_id,
    },
};
use iroha_futures::supervisor::ShutdownSignal;
use iroha_logger::debug;
use iroha_model_base::topology::LaneId;

use norito::{
    decode_from_bytes,
    json::{self, Map, Value},
};
use reqwest::Client;
use sorafs_car::ChunkStore;

use std::{
    borrow::Cow,
    fs::{self, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
pub(crate) const TAIKAI_SPOOL_SUBDIR: &str = "taikai";
pub(crate) use sorafs_car::taikai_publication::*;
pub(crate) const TAIKAI_ANCHOR_SENTINEL_PREFIX: &str = "taikai-anchor-";
pub(crate) const TAIKAI_ANCHOR_SENTINEL_SUFFIX: &str = ".ok";
pub(crate) const TAIKAI_ANCHOR_INVALID_SUFFIX: &str = ".invalid";
pub(crate) const TAIKAI_ANCHOR_REQUEST_PREFIX: &str = "taikai-anchor-request-";
pub(crate) const TAIKAI_ANCHOR_REQUEST_SUFFIX: &str = ".json";
pub(crate) const TAIKAI_ANCHOR_READY_PREFIX: &str = "taikai-ready-";
pub(crate) const TAIKAI_ANCHOR_READY_SUFFIX: &str = ".ok";
pub(crate) const TAIKAI_TRM_LINEAGE_PREFIX: &str = "taikai-trm-state-";
pub(crate) const TAIKAI_TRM_LINEAGE_SUFFIX: &str = ".json";
pub(crate) const TAIKAI_TRM_PENDING_PREFIX: &str = "taikai-trm-pending-";
pub(crate) const TAIKAI_TRM_PENDING_SUFFIX: &str = ".json";
pub(crate) const TAIKAI_TRM_LOCK_PREFIX: &str = "taikai-trm-lock-";
pub(crate) const TAIKAI_TRM_LOCK_SUFFIX: &str = ".lock";
pub(crate) const TAIKAI_LINEAGE_HINT_PREFIX: &str = "taikai-lineage";
/// Maximum envelopes selected for one page in an anchor-worker sweep.
pub(crate) const TAIKAI_ANCHOR_BATCH_MAX: usize = 16;
/// Retained replay-suppression window: four complete anchor-worker batches.
pub(crate) const TAIKAI_ANCHOR_ACK_RETENTION_MAX: usize = 4 * TAIKAI_ANCHOR_BATCH_MAX;
/// Maximum canonical JSON signed receipt stored as an anchor acknowledgement.
pub(crate) const TAIKAI_ANCHOR_SENTINEL_MAX_BYTES: usize = 8 * 1024;
/// Maximum decoded HTTP body accepted from the Taikai anchor.
pub(crate) const TAIKAI_ANCHOR_RESPONSE_MAX_BYTES: usize = TAIKAI_ANCHOR_SENTINEL_MAX_BYTES;
const TAIKAI_ANCHOR_FRAGMENT_MARKER: &[u8] = b"fragment-v1\n";
const TAIKAI_ANCHOR_WINDOW_MARKER: &[u8] = b"window-v1\n";
/// Maximum encoded Taikai segment envelope accepted by the anchor spool.
pub(crate) const TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES: usize = 256 * 1024;
/// Maximum encoded Taikai indexes JSON accepted by the anchor spool.
pub(crate) const TAIKAI_ANCHOR_INDEXES_MAX_BYTES: usize = 256 * 1024;
/// Maximum encoded Taikai signing manifest accepted by the anchor spool.
pub(crate) const TAIKAI_ANCHOR_SSM_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Maximum encoded Taikai routing manifest accepted by the anchor spool.
pub(crate) const TAIKAI_ANCHOR_TRM_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Maximum encoded Taikai lineage record or per-envelope hint.
pub(crate) const TAIKAI_ANCHOR_LINEAGE_MAX_BYTES: usize = 64 * 1024;
/// Maximum canonical JSON request capture sent to the anchor service.
///
/// This exceeds the base64 expansion of both capped 4 MiB manifests plus the
/// capped envelope, indexes, lineage, window seal, and JSON field overhead.
pub(crate) const TAIKAI_ANCHOR_REQUEST_MAX_BYTES: usize = 16 * 1024 * 1024;
#[allow(clippy::redundant_pub_crate)]
pub(crate) mod taikai_ingest {
    use super::*;
    use crate::secure_file_metadata::{self, SecureMetadata};

    use std::{
        cmp::Reverse,
        collections::BinaryHeap,
        ffi::OsStr,
        io::{self, Read, Write},
        sync::atomic::{AtomicU64, Ordering},
    };
    static ARTIFACT_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    pub(crate) const STREAM_LABEL_FALLBACK: &str = "<unknown>";
    pub(crate) struct EnvelopeArtifacts {
        pub envelope: TaikaiSegmentEnvelopeV1,
        pub envelope_bytes: Vec<u8>,
        pub indexes_json: Vec<u8>,
        pub telemetry: TaikaiTelemetrySample,
        pub car_digest: BlobDigest,
        pub ingest: TaikaiIngestPointer,
    }
    #[derive(Clone)]
    pub(crate) struct TaikaiTelemetrySample {
        pub event_id: String,
        pub stream_id: String,
        pub rendition_id: String,
        pub segment_sequence: u64,
        pub ingest_latency_ms: Option<u32>,
        pub live_edge_drift_ms: Option<i32>,
    }
    const TAIKAI_TRM_LINEAGE_VERSION: u64 = 1;
    #[derive(Clone, Debug, Eq, PartialEq)]
    struct TrmLineageRecord {
        alias_namespace: String,
        alias_name: String,
        manifest_digest_hex: String,
        window_start_sequence: u64,
        window_end_sequence: u64,
        artifact_base_id: Option<String>,
        updated_unix: u64,
    }
    /// Result of checking a routing manifest against durable alias lineage.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(crate) enum TrmLineageValidation {
        /// The routing manifest advances the alias lineage.
        Fresh,
        /// The exact routing-manifest artifact was already durably staged by
        /// an interrupted ingest at the same replay coordinates.
        ExactArtifactRetry,
    }
    impl TrmLineageValidation {
        /// Whether accepting this manifest represents a new alias-lineage
        /// rotation rather than recovery of an already committed rotation.
        pub(crate) const fn records_alias_rotation(self) -> bool {
            matches!(self, Self::Fresh)
        }
    }
    pub(crate) struct TrmLineageGuard {
        manifest_store_dir: PathBuf,
        alias_namespace: String,
        alias_name: String,
        _lock: TrmAliasLock,
        record_path: PathBuf,
        pending_path: PathBuf,
        previous: Option<TrmLineageRecord>,
        pending: Option<TrmLineageRecord>,
    }
    impl TrmLineageGuard {
        /// A committed routing window is a permanent replay boundary, including for
        /// renditions introduced after that window was anchored.
        fn require_open_sequence(
            previous: Option<&TrmLineageRecord>,
            sequence: u64,
        ) -> io::Result<()> {
            if previous.is_some_and(|prev| sequence <= prev.window_end_sequence) {
                return Err(io::Error::new(
                    ErrorKind::AlreadyExists,
                    "Taikai media sequence belongs to a closed routing window",
                ));
            }
            Ok(())
        }
        pub fn new(
            spool_dir: &Path,
            alias: &TaikaiAliasBinding,
        ) -> Result<Option<Self>, (StatusCode, String)> {
            if spool_dir.as_os_str().is_empty() {
                return Ok(None);
            }
            let base_dir = spool_dir.join(TAIKAI_SPOOL_SUBDIR);
            create_taikai_spool_dir_no_follow(&base_dir).map_err(|err| {
                internal_error(format!(
                    "failed to prepare Taikai spool directory `{}`: {err}",
                    base_dir.display()
                ))
            })?;
            let alias_slug = alias_slug(&alias.namespace, &alias.name);
            let lock = TrmAliasLock::acquire(&base_dir, &alias_slug)?;
            let record_path = lineage_record_path(&base_dir, &alias_slug);
            let pending_path = pending_lineage_record_path(&base_dir, &alias_slug);
            let previous = read_lineage_record(&record_path).map_err(|err| {
                internal_error(format!(
                    "failed to read Taikai routing manifest lineage `{}`: {err}",
                    record_path.display()
                ))
            })?;
            if let Some(previous) = &previous {
                validate_lineage_alias(previous, &alias.namespace, &alias.name, &record_path)
                    .map_err(|err| {
                        internal_error(format!(
                            "failed to validate Taikai routing manifest lineage `{}`: {err}",
                            record_path.display()
                        ))
                    })?;
            }
            let pending = read_lineage_record(&pending_path).map_err(|err| {
                internal_error(format!(
                    "failed to read pending Taikai routing manifest lineage `{}`: {err}",
                    pending_path.display()
                ))
            })?;
            if let Some(pending) = &pending {
                validate_lineage_alias(pending, &alias.namespace, &alias.name, &pending_path)
                    .map_err(|err| {
                        internal_error(format!(
                            "failed to validate pending Taikai routing manifest lineage `{}`: {err}",
                            pending_path.display()
                        ))
                    })?;
                if pending.artifact_base_id.is_none() {
                    return Err(internal_error(format!(
                        "pending Taikai routing manifest lineage `{}` is missing artifact provenance",
                        pending_path.display()
                    )));
                }
            }
            Ok(Some(Self {
                manifest_store_dir: spool_dir.to_path_buf(),
                alias_namespace: alias.namespace.clone(),
                alias_name: alias.name.clone(),
                _lock: lock,
                record_path,
                pending_path,
                previous,
                pending,
            }))
        }
        pub fn validate(
            &self,
            manifest: &TaikaiRoutingManifestV1,
            manifest_digest_hex: &str,
        ) -> Result<(), (StatusCode, String)> {
            if self.pending.is_some() {
                return Err(internal_error(format!(
                    "pending routing manifest lineage for alias {}.{} must be reconciled against the durable receipt log before validation",
                    self.alias_name, self.alias_namespace
                )));
            }
            if let Some(previous) = &self.previous {
                if previous.manifest_digest_hex == manifest_digest_hex {
                    return Err(bad_request(
                        META_TAIKAI_TRM,
                        format!(
                            "routing manifest digest `{manifest_digest_hex}` already accepted for alias {}.{}",
                            self.alias_name, self.alias_namespace
                        ),
                    ));
                }
                if manifest.segment_window.start_sequence <= previous.window_end_sequence {
                    return Err(bad_request(
                        META_TAIKAI_TRM,
                        format!(
                            "routing manifest window {}–{} overlaps previously accepted window {}–{} for alias {}.{}",
                            manifest.segment_window.start_sequence,
                            manifest.segment_window.end_sequence,
                            previous.window_start_sequence,
                            previous.window_end_sequence,
                            self.alias_name,
                            self.alias_namespace
                        ),
                    ));
                }
                let expected_start = previous
                    .window_end_sequence
                    .checked_add(1)
                    .ok_or_else(|| {
                        internal_error(
                            "committed Taikai routing manifest lineage has no representable successor"
                                .into(),
                        )
                    })?;
                if manifest.segment_window.start_sequence != expected_start {
                    return Err(bad_request(
                        META_TAIKAI_TRM,
                        format!(
                            "routing manifest window {}–{} does not immediately follow previously accepted window {}–{} for alias {}.{}; expected start {expected_start}",
                            manifest.segment_window.start_sequence,
                            manifest.segment_window.end_sequence,
                            previous.window_start_sequence,
                            previous.window_end_sequence,
                            self.alias_name,
                            self.alias_namespace
                        ),
                    ));
                }
            } else if manifest.segment_window.start_sequence != 0 {
                return Err(bad_request(
                    META_TAIKAI_TRM,
                    format!(
                        "initial routing manifest window for alias {}.{} must start at sequence 0",
                        self.alias_name, self.alias_namespace
                    ),
                ));
            }
            Ok(())
        }
        /// Validate one ingest, admitting an exact retry only when the
        /// previously staged TRM is bound to the same replay coordinates and
        /// has identical bytes.
        #[allow(clippy::too_many_arguments)]
        pub fn validate_ingest_retry(
            &self,
            manifest: &TaikaiRoutingManifestV1,
            manifest_digest_hex: &str,
            lane_id: LaneId,
            epoch: u64,
            sequence: u64,
            storage_ticket: &StorageTicketId,
            fingerprint: &ReplayFingerprint,
            trm_bytes: &[u8],
        ) -> Result<TrmLineageValidation, (StatusCode, String)> {
            let artifact_base_id =
                taikai_artifact_base_id(lane_id, epoch, sequence, storage_ticket, fingerprint);
            if let Some(previous) = &self.previous
                && previous.manifest_digest_hex == manifest_digest_hex
                && previous.window_start_sequence == manifest.segment_window.start_sequence
                && previous.window_end_sequence == manifest.segment_window.end_sequence
                && previous.artifact_base_id.as_deref() == Some(artifact_base_id.as_str())
            {
                match validate_existing_trm_retry_artifact(
                    &self.manifest_store_dir,
                    lane_id,
                    epoch,
                    sequence,
                    storage_ticket,
                    fingerprint,
                    trm_bytes,
                ) {
                    Ok(()) => return Ok(TrmLineageValidation::ExactArtifactRetry),
                    Err(err) if err.kind() == ErrorKind::NotFound => {}
                    Err(err) => {
                        return Err(internal_error(format!(
                            "failed to validate exact Taikai routing manifest retry artifact: {err}"
                        )));
                    }
                }
            }
            self.validate(manifest, manifest_digest_hex)?;
            Ok(TrmLineageValidation::Fresh)
        }
        /// Reconcile an interrupted two-phase lineage update against the
        /// cryptographically verified durable receipt log.
        ///
        /// A pending record without its exact receipt is discarded. A pending
        /// record with that receipt is promoted after its staged TRM bytes are
        /// re-read and matched to the recorded digest. This makes the receipt,
        /// rather than an earlier artifact write, the lineage commit point.
        pub fn recover_pending(
            &mut self,
            receipt_log: &DaReceiptLog,
        ) -> Result<(), (StatusCode, String)> {
            let Some(pending) = self.pending.clone() else {
                return Ok(());
            };
            if self.previous.as_ref() == Some(&pending) {
                self.remove_pending_record()?;
                return Ok(());
            }
            validate_lineage_successor(self.previous.as_ref(), &pending).map_err(|err| {
                internal_error(format!(
                    "failed to validate pending Taikai routing manifest lineage `{}`: {err}",
                    self.pending_path.display()
                ))
            })?;
            let artifact_base_id = pending.artifact_base_id.as_deref().ok_or_else(|| {
                internal_error(
                    "pending Taikai routing manifest lineage is missing artifact provenance"
                        .to_owned(),
                )
            })?;
            let coordinates = parse_taikai_artifact_base_id(artifact_base_id).map_err(|err| {
                internal_error(format!(
                    "failed to parse pending Taikai routing manifest artifact identity: {err}"
                ))
            })?;
            if coordinates.storage_ticket.as_bytes() != coordinates.fingerprint.as_bytes() {
                return Err(internal_error(
                    "pending Taikai routing manifest artifact identity does not bind the storage ticket to its replay fingerprint"
                        .to_owned(),
                ));
            }
            let receipt = receipt_log
                .receipt_for_duplicate(
                    LaneEpoch::new(coordinates.lane_id, coordinates.epoch),
                    coordinates.sequence,
                    coordinates.fingerprint,
                )
                .map_err(|err| {
                    internal_error(format!(
                        "failed to verify the receipt for pending Taikai routing manifest lineage: {err}"
                    ))
                })?;
            let Some((_, receipt)) = receipt else {
                self.remove_pending_record()?;
                return Ok(());
            };
            if receipt.storage_ticket != coordinates.storage_ticket {
                return Err(internal_error(
                    "pending Taikai routing manifest lineage does not match the durable receipt storage ticket"
                        .to_owned(),
                ));
            }
            validate_pending_trm_artifact(&self.manifest_store_dir, &pending).map_err(|err| {
                internal_error(format!(
                    "failed to verify the TRM for pending Taikai routing manifest lineage: {err}"
                ))
            })?;
            write_lineage_record(&self.record_path, &pending).map_err(|err| {
                internal_error(format!(
                    "failed to promote Taikai routing manifest lineage `{}`: {err}",
                    self.record_path.display()
                ))
            })?;
            self.previous = Some(pending);
            self.remove_pending_record()?;
            Ok(())
        }
        /// Stage an alias-lineage advance before the exact durable receipt is
        /// appended. The staged record is not authoritative until
        /// [`Self::recover_pending`] verifies that receipt.
        #[allow(clippy::too_many_arguments)]
        pub fn stage_ingest(
            &mut self,
            window: TaikaiSegmentWindow,
            manifest_digest_hex: &str,
            lane_id: LaneId,
            epoch: u64,
            sequence: u64,
            storage_ticket: &StorageTicketId,
            fingerprint: &ReplayFingerprint,
        ) -> Result<(), (StatusCode, String)> {
            if self.pending.is_some() {
                return Err(internal_error(format!(
                    "pending routing manifest lineage for alias {}.{} was not reconciled before staging",
                    self.alias_name, self.alias_namespace
                )));
            }
            let artifact_base_id =
                taikai_artifact_base_id(lane_id, epoch, sequence, storage_ticket, fingerprint);
            let record = self.build_record(window, manifest_digest_hex, Some(artifact_base_id))?;
            validate_lineage_successor(self.previous.as_ref(), &record).map_err(|err| {
                internal_error(format!(
                    "failed to validate staged Taikai routing manifest lineage: {err}"
                ))
            })?;
            write_lineage_record(&self.pending_path, &record).map_err(|err| {
                internal_error(format!(
                    "failed to stage Taikai routing manifest lineage `{}`: {err}",
                    self.pending_path.display()
                ))
            })?;
            self.pending = Some(record);
            Ok(())
        }
        pub fn persist_lineage_hint(
            &self,
            lane_id: LaneId,
            epoch: u64,
            sequence: u64,
            storage_ticket: &StorageTicketId,
            fingerprint: &ReplayFingerprint,
        ) -> Result<(), (StatusCode, String)> {
            let bytes = build_lineage_hint_bytes(
                &self.alias_namespace,
                &self.alias_name,
                self.previous.as_ref(),
            )
            .map_err(|err| {
                internal_error(format!(
                    "failed to build Taikai routing manifest lineage hint: {err}"
                ))
            })?;
            persist_artifact(
                &self.manifest_store_dir,
                lane_id,
                epoch,
                sequence,
                storage_ticket,
                fingerprint,
                TAIKAI_LINEAGE_HINT_PREFIX,
                "json",
                &bytes,
                TAIKAI_ANCHOR_LINEAGE_MAX_BYTES,
            )
            .map_err(|err| {
                internal_error(format!(
                    "failed to persist Taikai routing manifest lineage hint in `{}`: {err}",
                    self.manifest_store_dir.display()
                ))
            })?;
            Ok(())
        }
        #[cfg(test)]
        pub fn commit(
            &mut self,
            window: TaikaiSegmentWindow,
            manifest_digest_hex: &str,
        ) -> Result<(), (StatusCode, String)> {
            self.commit_record(window, manifest_digest_hex, None)
        }
        /// Commit test-fixture lineage with deterministic artifact identity.
        ///
        /// Production ingest uses [`Self::stage_ingest`] followed by
        /// [`Self::recover_pending`] at the durable receipt boundary.
        #[cfg(test)]
        #[allow(clippy::too_many_arguments)]
        pub fn commit_ingest(
            &mut self,
            window: TaikaiSegmentWindow,
            manifest_digest_hex: &str,
            lane_id: LaneId,
            epoch: u64,
            sequence: u64,
            storage_ticket: &StorageTicketId,
            fingerprint: &ReplayFingerprint,
        ) -> Result<(), (StatusCode, String)> {
            let artifact_base_id =
                taikai_artifact_base_id(lane_id, epoch, sequence, storage_ticket, fingerprint);
            self.commit_record(window, manifest_digest_hex, Some(artifact_base_id))
        }
        #[cfg(test)]
        fn commit_record(
            &mut self,
            window: TaikaiSegmentWindow,
            manifest_digest_hex: &str,
            artifact_base_id: Option<String>,
        ) -> Result<(), (StatusCode, String)> {
            let record = self.build_record(window, manifest_digest_hex, artifact_base_id)?;
            validate_lineage_successor(self.previous.as_ref(), &record).map_err(|err| {
                internal_error(format!(
                    "failed to validate Taikai routing manifest lineage before commit: {err}"
                ))
            })?;
            write_lineage_record(&self.record_path, &record).map_err(|err| {
                internal_error(format!(
                    "failed to persist Taikai routing manifest lineage `{}`: {err}",
                    self.record_path.display()
                ))
            })?;
            self.previous = Some(record);
            Ok(())
        }
        fn build_record(
            &self,
            window: TaikaiSegmentWindow,
            manifest_digest_hex: &str,
            artifact_base_id: Option<String>,
        ) -> Result<TrmLineageRecord, (StatusCode, String)> {
            validate_manifest_digest_hex(manifest_digest_hex).map_err(|err| {
                internal_error(format!(
                    "failed to validate Taikai routing manifest digest before lineage commit: {err}"
                ))
            })?;
            window.validate().map_err(|err| {
                internal_error(format!(
                    "failed to validate Taikai routing manifest window before lineage commit: {err}"
                ))
            })?;
            Ok(TrmLineageRecord {
                alias_namespace: self.alias_namespace.clone(),
                alias_name: self.alias_name.clone(),
                manifest_digest_hex: manifest_digest_hex.to_owned(),
                window_start_sequence: window.start_sequence,
                window_end_sequence: window.end_sequence,
                artifact_base_id,
                updated_unix: current_unix_seconds(),
            })
        }
        fn remove_pending_record(&mut self) -> Result<(), (StatusCode, String)> {
            remove_lineage_record(&self.pending_path).map_err(|err| {
                internal_error(format!(
                    "failed to remove pending Taikai routing manifest lineage `{}`: {err}",
                    self.pending_path.display()
                ))
            })?;
            self.pending = None;
            Ok(())
        }
    }
    /// Recover every interrupted alias-lineage transaction before an anchor
    /// worker can observe a receipt-backed envelope.
    pub fn recover_pending_lineages(
        spool_dir: &Path,
        receipt_log: &DaReceiptLog,
    ) -> Result<(), (StatusCode, String)> {
        if spool_dir.as_os_str().is_empty() {
            return Ok(());
        }
        let base_dir = spool_dir.join(TAIKAI_SPOOL_SUBDIR);
        let entries = match fs::read_dir(&base_dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
            Err(err) => {
                return Err(internal_error(format!(
                    "failed to scan pending Taikai routing manifest lineages in `{}`: {err}",
                    base_dir.display()
                )));
            }
        };
        for entry in entries {
            let entry = entry.map_err(|err| {
                internal_error(format!(
                    "failed to enumerate pending Taikai routing manifest lineages in `{}`: {err}",
                    base_dir.display()
                ))
            })?;
            let path = entry.path();
            let Some(name) = path.file_name().and_then(OsStr::to_str) else {
                continue;
            };
            if !name.starts_with(TAIKAI_TRM_PENDING_PREFIX)
                || !name.ends_with(TAIKAI_TRM_PENDING_SUFFIX)
            {
                continue;
            }
            let pending = read_lineage_record(&path)
                .map_err(|err| {
                    internal_error(format!(
                        "failed to read pending Taikai routing manifest lineage `{}`: {err}",
                        path.display()
                    ))
                })?
                .ok_or_else(|| {
                    internal_error(format!(
                        "pending Taikai routing manifest lineage disappeared during recovery: {}",
                        path.display()
                    ))
                })?;
            let alias = TaikaiAliasBinding {
                name: pending.alias_name.clone(),
                namespace: pending.alias_namespace.clone(),
                proof: Vec::new(),
            };
            let expected_path =
                pending_lineage_record_path(&base_dir, &alias_slug(&alias.namespace, &alias.name));
            if path != expected_path {
                return Err(internal_error(format!(
                    "pending Taikai routing manifest lineage filename does not match its alias: {}",
                    path.display()
                )));
            }
            let mut guard = TrmLineageGuard::new(spool_dir, &alias)?.ok_or_else(|| {
                internal_error("Taikai lineage recovery requires durable storage".to_owned())
            })?;
            guard.recover_pending(receipt_log)?;
        }
        Ok(())
    }
    struct TrmAliasLock {
        _file: fs::File,
    }
    impl TrmAliasLock {
        fn acquire(base_dir: &Path, slug: &str) -> Result<Self, (StatusCode, String)> {
            let path = base_dir.join(format!(
                "{TAIKAI_TRM_LOCK_PREFIX}{slug}{TAIKAI_TRM_LOCK_SUFFIX}"
            ));
            let before = match secure_file_metadata::from_path(&path) {
                Ok(metadata) => Some(metadata),
                Err(err) if err.kind() == ErrorKind::NotFound => None,
                Err(err) => {
                    return Err(internal_error(format!(
                        "failed to inspect Taikai routing manifest lock `{}`: {err}",
                        path.display()
                    )));
                }
            };
            if before.as_ref().is_some_and(|metadata| {
                !secure_file_metadata::is_direct_file(metadata)
                    || secure_file_metadata::number_of_links(metadata) != Some(1)
                    || metadata.len() != 0
            }) {
                return Err(internal_error(format!(
                    "Taikai routing manifest lock is not an empty single-link regular file: {}",
                    path.display()
                )));
            }
            let mut options = OpenOptions::new();
            options.read(true).write(true).create(true);
            set_taikai_no_follow_open_options(&mut options);
            set_taikai_lock_share_mode(&mut options);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            let file = options.open(&path).map_err(|err| {
                internal_error(format!(
                    "failed to open Taikai routing manifest lock `{}`: {err}",
                    path.display()
                ))
            })?;
            let opened = secure_file_metadata::from_file(&file).map_err(|err| {
                internal_error(format!(
                    "failed to inspect open Taikai routing manifest lock `{}`: {err}",
                    path.display()
                ))
            })?;
            let linked = secure_file_metadata::from_path(&path).map_err(|err| {
                internal_error(format!(
                    "failed to re-inspect Taikai routing manifest lock `{}`: {err}",
                    path.display()
                ))
            })?;
            if !secure_file_metadata::is_direct_file(&opened)
                || !secure_file_metadata::is_direct_file(&linked)
                || secure_file_metadata::number_of_links(&opened) != Some(1)
                || secure_file_metadata::number_of_links(&linked) != Some(1)
                || opened.len() != 0
                || linked.len() != 0
                || before
                    .as_ref()
                    .is_some_and(|metadata| !secure_file_metadata::same_file(metadata, &opened))
                || !secure_file_metadata::same_file(&opened, &linked)
            {
                return Err(internal_error(format!(
                    "Taikai routing manifest lock changed identity while opening: {}",
                    path.display()
                )));
            }
            match file.try_lock() {
                Ok(()) => {}
                Err(fs::TryLockError::WouldBlock) => {
                    return Err((
                        StatusCode::SERVICE_UNAVAILABLE,
                        format!("routing manifest lock busy for alias slug `{slug}`; retry later"),
                    ));
                }
                Err(fs::TryLockError::Error(err)) => {
                    return Err(internal_error(format!(
                        "failed to lock Taikai routing manifest lock `{}`: {err}",
                        path.display()
                    )));
                }
            }
            let locked_link = secure_file_metadata::from_path(&path).map_err(|err| {
                internal_error(format!(
                    "failed to inspect locked Taikai routing manifest lock `{}`: {err}",
                    path.display()
                ))
            })?;
            if !secure_file_metadata::is_direct_file(&locked_link)
                || secure_file_metadata::number_of_links(&locked_link) != Some(1)
                || locked_link.len() != 0
                || !secure_file_metadata::same_file(&opened, &locked_link)
            {
                return Err(internal_error(format!(
                    "Taikai routing manifest lock changed identity while acquiring ownership: {}",
                    path.display()
                )));
            }
            file.sync_all().map_err(|err| {
                internal_error(format!(
                    "failed to sync Taikai routing manifest lock `{}`: {err}",
                    path.display()
                ))
            })?;
            sync_parent_dir(&path).map_err(|err| {
                internal_error(format!(
                    "failed to sync Taikai routing manifest lock directory `{}`: {err}",
                    base_dir.display()
                ))
            })?;
            Ok(Self { _file: file })
        }
    }
    fn alias_slug(namespace: &str, name: &str) -> String {
        let mut hasher = Blake3Hasher::new();
        hasher.update(namespace.as_bytes());
        hasher.update(&[0xFF]);
        hasher.update(name.as_bytes());
        let digest = hasher.finalize();
        let digest_hex = hex::encode(&digest.as_bytes()[..6]);
        format!(
            "{}-{}-{digest_hex}",
            sanitize_alias_component(namespace),
            sanitize_alias_component(name)
        )
    }
    fn sanitize_alias_component(component: &str) -> String {
        component
            .chars()
            .map(|ch| match ch {
                'A'..='Z' => ch.to_ascii_lowercase(),
                'a'..='z' | '0'..='9' => ch,
                _ => '-',
            })
            .collect()
    }
    fn lineage_record_path(base_dir: &Path, slug: &str) -> PathBuf {
        base_dir.join(format!(
            "{TAIKAI_TRM_LINEAGE_PREFIX}{slug}{TAIKAI_TRM_LINEAGE_SUFFIX}"
        ))
    }
    fn pending_lineage_record_path(base_dir: &Path, slug: &str) -> PathBuf {
        base_dir.join(format!(
            "{TAIKAI_TRM_PENDING_PREFIX}{slug}{TAIKAI_TRM_PENDING_SUFFIX}"
        ))
    }
    fn current_unix_seconds() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }
    pub(super) fn ensure_taikai_artifact_size(
        label: &str,
        actual: usize,
        maximum: usize,
    ) -> io::Result<()> {
        if actual > maximum {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("{label} is {actual} bytes, exceeding the {maximum}-byte limit"),
            ));
        }
        Ok(())
    }
    fn read_regular_taikai_file_bounded(
        path: &Path,
        label: &str,
        maximum: usize,
    ) -> io::Result<Vec<u8>> {
        let before = secure_file_metadata::from_path(path)?;
        validate_regular_taikai_metadata(path, label, &before)?;
        let maximum_u64 = u64::try_from(maximum).unwrap_or(u64::MAX);
        if before.len() > maximum_u64 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "{label} is {} bytes, exceeding the {maximum}-byte limit: {}",
                    before.len(),
                    path.display()
                ),
            ));
        }
        #[cfg(windows)]
        let mut file = secure_file_metadata::open_direct_file(path)?;
        #[cfg(not(windows))]
        let mut file = {
            let mut options = OpenOptions::new();
            options.read(true);
            set_taikai_no_follow_open_options(&mut options);
            options.open(path)?
        };
        let opened = secure_file_metadata::from_file(&file)?;
        validate_regular_taikai_metadata(path, label, &opened)?;
        let linked = secure_file_metadata::from_path(path)?;
        validate_regular_taikai_metadata(path, label, &linked)?;
        if !secure_file_metadata::same_file(&before, &opened)
            || !secure_file_metadata::same_file(&opened, &linked)
        {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("{label} changed identity while opening: {}", path.display()),
            ));
        }
        let capacity = usize::try_from(opened.len()).unwrap_or(0);
        let mut bytes = Vec::with_capacity(capacity);
        Read::by_ref(&mut file)
            .take(maximum_u64.saturating_add(1))
            .read_to_end(&mut bytes)?;
        ensure_taikai_artifact_size(label, bytes.len(), maximum)?;
        revalidate_regular_taikai_read(path, &file, &opened, bytes.len(), label)?;
        Ok(bytes)
    }
    fn validate_regular_taikai_metadata(
        path: &Path,
        label: &str,
        metadata: &SecureMetadata,
    ) -> io::Result<()> {
        if !secure_file_metadata::is_direct_file(metadata) {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("{label} is not a regular file: {}", path.display()),
            ));
        }
        Ok(())
    }
    fn revalidate_regular_taikai_read(
        path: &Path,
        file: &fs::File,
        original: &SecureMetadata,
        bytes_len: usize,
        label: &str,
    ) -> io::Result<()> {
        let opened_after = secure_file_metadata::from_file(file)?;
        let linked_after = secure_file_metadata::from_path(path)?;
        validate_regular_taikai_metadata(path, label, &opened_after)?;
        validate_regular_taikai_metadata(path, label, &linked_after)?;
        if !secure_file_metadata::unchanged(original, &opened_after)
            || !secure_file_metadata::unchanged(&opened_after, &linked_after)
            || u64::try_from(bytes_len).ok() != Some(original.len())
        {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("{label} changed while reading: {}", path.display()),
            ));
        }
        Ok(())
    }
    #[cfg(unix)]
    fn set_taikai_no_follow_open_options(options: &mut OpenOptions) {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    fn set_taikai_no_follow_open_options(options: &mut OpenOptions) {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(not(any(unix, windows)))]
    fn set_taikai_no_follow_open_options(_options: &mut OpenOptions) {}
    #[cfg(windows)]
    fn set_taikai_lock_share_mode(options: &mut OpenOptions) {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_SHARE_READ_WRITE: u32 = 0x0000_0001 | 0x0000_0002;
        options.share_mode(FILE_SHARE_READ_WRITE);
    }
    #[cfg(not(windows))]
    fn set_taikai_lock_share_mode(_options: &mut OpenOptions) {}
    fn create_taikai_spool_dir_no_follow(base_dir: &Path) -> io::Result<()> {
        fs::create_dir_all(base_dir)?;
        validate_taikai_spool_dir_no_follow(base_dir)
    }
    fn validate_taikai_spool_dir_no_follow(base_dir: &Path) -> io::Result<()> {
        let metadata = fs::symlink_metadata(base_dir)?;
        validate_taikai_spool_dir_metadata(base_dir, &metadata)
    }
    fn validate_taikai_spool_dir_metadata(
        base_dir: &Path,
        metadata: &fs::Metadata,
    ) -> io::Result<()> {
        let is_direct_directory =
            !metadata.file_type().is_symlink() && metadata.file_type().is_dir();
        #[cfg(windows)]
        let is_direct_directory = {
            use std::os::windows::fs::MetadataExt as _;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
            is_direct_directory && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
        };
        if !is_direct_directory {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "Taikai spool directory `{}` is not a direct directory",
                    base_dir.display()
                ),
            ));
        }
        Ok(())
    }
    fn read_lineage_record(path: &Path) -> io::Result<Option<TrmLineageRecord>> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        if !metadata.file_type().is_file() {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "Taikai routing manifest lineage record is not a regular file: {}",
                    path.display()
                ),
            ));
        }
        let bytes = read_regular_taikai_file_bounded(
            path,
            "Taikai routing manifest lineage record",
            TAIKAI_ANCHOR_LINEAGE_MAX_BYTES,
        )?;
        let value: Value =
            json::from_slice(&bytes).map_err(|err| io::Error::other(err.to_string()))?;
        let map = value.as_object().ok_or_else(|| {
            io::Error::other("Taikai routing manifest lineage record must be a JSON object")
        })?;
        let version = map.get("version").and_then(Value::as_u64).ok_or_else(|| {
            invalid_lineage_record("Taikai routing manifest lineage record missing version")
        })?;
        if version != TAIKAI_TRM_LINEAGE_VERSION {
            return Err(invalid_lineage_record(format!(
                "unsupported Taikai routing manifest lineage record version {version}"
            )));
        }
        let alias_namespace = map
            .get("alias_namespace")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                io::Error::other("Taikai routing manifest lineage record missing alias_namespace")
            })?
            .to_owned();
        let alias_name = map
            .get("alias_name")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                io::Error::other("Taikai routing manifest lineage record missing alias_name")
            })?
            .to_owned();
        let manifest_digest_hex = map
            .get("manifest_digest_hex")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                io::Error::other(
                    "Taikai routing manifest lineage record missing manifest_digest_hex",
                )
            })?
            .to_owned();
        validate_manifest_digest_hex(&manifest_digest_hex)?;
        let window_start_sequence = map
            .get("window_start_sequence")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                io::Error::other(
                    "Taikai routing manifest lineage record missing window_start_sequence",
                )
            })?;
        let window_end_sequence = map
            .get("window_end_sequence")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                io::Error::other(
                    "Taikai routing manifest lineage record missing window_end_sequence",
                )
            })?;
        if window_start_sequence > window_end_sequence {
            return Err(invalid_lineage_record(
                "Taikai routing manifest lineage record window_start_sequence exceeds window_end_sequence",
            ));
        }
        TaikaiSegmentWindow::new(window_start_sequence, window_end_sequence)
            .validate()
            .map_err(|err| {
                invalid_lineage_record(format!(
                    "Taikai routing manifest lineage record has an invalid segment window: {err}"
                ))
            })?;
        let artifact_base_id = match map.get("artifact_base_id") {
            None => None,
            Some(value) => {
                let base_id = value.as_str().ok_or_else(|| {
                    invalid_lineage_record(
                        "Taikai routing manifest lineage record artifact_base_id must be a string",
                    )
                })?;
                validate_taikai_artifact_base_id(base_id)?;
                Some(base_id.to_owned())
            }
        };
        let updated_unix = map
            .get("updated_unix")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                invalid_lineage_record(
                    "Taikai routing manifest lineage record missing updated_unix",
                )
            })?;
        Ok(Some(TrmLineageRecord {
            alias_namespace,
            alias_name,
            manifest_digest_hex,
            window_start_sequence,
            window_end_sequence,
            artifact_base_id,
            updated_unix,
        }))
    }
    fn write_lineage_record(path: &Path, record: &TrmLineageRecord) -> io::Result<()> {
        let mut map = Map::new();
        map.insert("version".into(), Value::from(TAIKAI_TRM_LINEAGE_VERSION));
        map.insert(
            "alias_namespace".into(),
            Value::from(record.alias_namespace.clone()),
        );
        map.insert("alias_name".into(), Value::from(record.alias_name.clone()));
        map.insert(
            "manifest_digest_hex".into(),
            Value::from(record.manifest_digest_hex.clone()),
        );
        map.insert(
            "window_start_sequence".into(),
            Value::from(record.window_start_sequence),
        );
        map.insert(
            "window_end_sequence".into(),
            Value::from(record.window_end_sequence),
        );
        if let Some(artifact_base_id) = &record.artifact_base_id {
            map.insert(
                "artifact_base_id".into(),
                Value::from(artifact_base_id.clone()),
            );
        }
        map.insert("updated_unix".into(), Value::from(record.updated_unix));
        let rendered = json::to_json_pretty(&Value::Object(map))
            .map_err(|err| io::Error::other(err.to_string()))?;
        let tmp_path = path.with_extension(format!("tmp-{}", artifact_temp_suffix()?));
        match open_new_private_artifact(&tmp_path) {
            Ok(mut file) => {
                if let Err(err) = file.write_all(rendered.as_bytes()) {
                    return Err(temp_artifact_write_error(&tmp_path, err));
                }
                if let Err(err) = file.sync_all() {
                    return Err(temp_artifact_write_error(&tmp_path, err));
                }
            }
            Err(err) => return Err(temp_artifact_write_error(&tmp_path, err)),
        }
        if let Err(err) = fs::rename(&tmp_path, path) {
            remove_temp_artifact(&tmp_path)?;
            return Err(err);
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            sync_dir(parent)?;
        }
        Ok(())
    }
    fn remove_lineage_record(path: &Path) -> io::Result<()> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_file() => {}
            Ok(_) => {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    format!(
                        "Taikai routing manifest lineage record is not a regular file: {}",
                        path.display()
                    ),
                ));
            }
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        }
        fs::remove_file(path)?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            sync_dir(parent)?;
        }
        Ok(())
    }
    fn validate_lineage_alias(
        record: &TrmLineageRecord,
        expected_namespace: &str,
        expected_name: &str,
        path: &Path,
    ) -> io::Result<()> {
        if record.alias_namespace != expected_namespace || record.alias_name != expected_name {
            return Err(invalid_lineage_record(format!(
                "Taikai routing manifest lineage record `{}` belongs to alias {}.{} instead of {}.{}",
                path.display(),
                record.alias_name,
                record.alias_namespace,
                expected_name,
                expected_namespace
            )));
        }
        Ok(())
    }
    fn validate_manifest_digest_hex(digest: &str) -> io::Result<()> {
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid_lineage_record(
                "Taikai routing manifest lineage record manifest_digest_hex must be 32-byte lowercase hex",
            ));
        }
        let bytes = hex::decode(digest).map_err(|err| invalid_lineage_record(err.to_string()))?;
        if bytes.len() != 32 {
            return Err(invalid_lineage_record(
                "Taikai routing manifest lineage record manifest_digest_hex must decode to 32 bytes",
            ));
        }
        Ok(())
    }
    fn validate_taikai_artifact_base_id(base_id: &str) -> io::Result<()> {
        let mut components = base_id.split('-');
        for width in [8, 16, 16, 64, 64] {
            let Some(component) = components.next() else {
                return Err(invalid_lineage_record(
                    "Taikai routing manifest lineage record artifact_base_id must be canonical lowercase hex",
                ));
            };
            if component.len() != width
                || !component
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return Err(invalid_lineage_record(
                    "Taikai routing manifest lineage record artifact_base_id must be canonical lowercase hex",
                ));
            }
        }
        if components.next().is_some() {
            return Err(invalid_lineage_record(
                "Taikai routing manifest lineage record artifact_base_id must be canonical lowercase hex",
            ));
        }
        Ok(())
    }
    struct TaikaiArtifactCoordinates {
        lane_id: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: StorageTicketId,
        fingerprint: ReplayFingerprint,
    }
    fn parse_taikai_artifact_base_id(base_id: &str) -> io::Result<TaikaiArtifactCoordinates> {
        validate_taikai_artifact_base_id(base_id)?;
        let mut components = base_id.split('-');
        let lane_id = u32::from_str_radix(components.next().unwrap_or_default(), 16)
            .map(LaneId::new)
            .map_err(|err| invalid_lineage_record(err.to_string()))?;
        let epoch = u64::from_str_radix(components.next().unwrap_or_default(), 16)
            .map_err(|err| invalid_lineage_record(err.to_string()))?;
        let sequence = u64::from_str_radix(components.next().unwrap_or_default(), 16)
            .map_err(|err| invalid_lineage_record(err.to_string()))?;
        let mut storage_ticket = [0_u8; 32];
        hex::decode_to_slice(components.next().unwrap_or_default(), &mut storage_ticket)
            .map_err(|err| invalid_lineage_record(err.to_string()))?;
        let mut fingerprint = [0_u8; 32];
        hex::decode_to_slice(components.next().unwrap_or_default(), &mut fingerprint)
            .map_err(|err| invalid_lineage_record(err.to_string()))?;
        Ok(TaikaiArtifactCoordinates {
            lane_id,
            epoch,
            sequence,
            storage_ticket: StorageTicketId::new(storage_ticket),
            fingerprint: ReplayFingerprint::from(fingerprint),
        })
    }
    fn validate_lineage_successor(
        previous: Option<&TrmLineageRecord>,
        candidate: &TrmLineageRecord,
    ) -> io::Result<()> {
        if let Some(previous) = previous {
            if previous.manifest_digest_hex == candidate.manifest_digest_hex {
                return Err(invalid_lineage_record(
                    "pending Taikai routing manifest repeats the committed manifest digest",
                ));
            }
            if candidate.window_start_sequence <= previous.window_end_sequence {
                return Err(invalid_lineage_record(
                    "pending Taikai routing manifest overlaps the committed segment window",
                ));
            }
            let expected_start = previous.window_end_sequence.checked_add(1).ok_or_else(|| {
                invalid_lineage_record(
                    "committed Taikai routing manifest lineage has no representable successor",
                )
            })?;
            if candidate.window_start_sequence != expected_start {
                return Err(invalid_lineage_record(format!(
                    "pending Taikai routing manifest starts at sequence {}; expected contiguous successor {expected_start}",
                    candidate.window_start_sequence
                )));
            }
        } else if candidate.window_start_sequence != 0 {
            return Err(invalid_lineage_record(
                "initial Taikai routing manifest lineage must start at sequence 0",
            ));
        }
        Ok(())
    }
    fn validate_pending_trm_artifact(
        manifest_store_dir: &Path,
        pending: &TrmLineageRecord,
    ) -> io::Result<()> {
        let artifact_base_id = pending.artifact_base_id.as_deref().ok_or_else(|| {
            invalid_lineage_record(
                "pending Taikai routing manifest lineage is missing artifact provenance",
            )
        })?;
        validate_taikai_artifact_base_id(artifact_base_id)?;
        let path = manifest_store_dir
            .join(TAIKAI_SPOOL_SUBDIR)
            .join(format!("taikai-trm-{artifact_base_id}.norito"));
        let bytes = read_regular_taikai_file_bounded(
            &path,
            "pending Taikai routing manifest",
            TAIKAI_ANCHOR_TRM_MAX_BYTES,
        )?;
        let observed = hex::encode(blake3_hash(&bytes).as_bytes());
        if observed != pending.manifest_digest_hex {
            return Err(invalid_lineage_record(format!(
                "pending Taikai routing manifest digest mismatch at {}",
                path.display()
            )));
        }
        Ok(())
    }
    fn invalid_lineage_record(message: impl Into<String>) -> io::Error {
        io::Error::new(ErrorKind::InvalidData, message.into())
    }
    fn sync_dir(path: &Path) -> io::Result<()> {
        #[cfg(windows)]
        {
            let directory = iroha_fs::OwnerDirectory::open(path)?;
            directory.sync()?;
            directory.revalidate()
        }
        #[cfg(not(windows))]
        {
            let file = fs::File::open(path)?;
            file.sync_all()
        }
    }
    fn build_lineage_hint_bytes(
        alias_namespace: &str,
        alias_name: &str,
        previous: Option<&TrmLineageRecord>,
    ) -> Result<Vec<u8>, io::Error> {
        let mut map = Map::new();
        map.insert("version".into(), Value::from(1));
        map.insert(
            "alias_namespace".into(),
            Value::from(alias_namespace.to_owned()),
        );
        map.insert("alias_name".into(), Value::from(alias_name.to_owned()));
        if let Some(previous) = previous {
            map.insert(
                "previous_manifest_digest_hex".into(),
                Value::from(previous.manifest_digest_hex.clone()),
            );
            map.insert(
                "previous_window_start_sequence".into(),
                Value::from(previous.window_start_sequence),
            );
            map.insert(
                "previous_window_end_sequence".into(),
                Value::from(previous.window_end_sequence),
            );
            map.insert(
                "previous_updated_unix".into(),
                Value::from(previous.updated_unix),
            );
        } else {
            map.insert("previous_manifest_digest_hex".into(), Value::Null);
            map.insert("previous_window_start_sequence".into(), Value::Null);
            map.insert("previous_window_end_sequence".into(), Value::Null);
            map.insert("previous_updated_unix".into(), Value::Null);
        }
        let rendered = json::to_json_pretty(&Value::Object(map))
            .map_err(|err| io::Error::other(err.to_string()))?;
        Ok(rendered.into_bytes())
    }
    pub(crate) fn build_envelope(
        manifest: &ManifestArtifacts,
        chunk_store: &ChunkStore,
        canonical_payload: &[u8],
        chunking_observer: Option<&dyn Fn(Duration)>,
    ) -> Result<EnvelopeArtifacts, (StatusCode, String)> {
        let envelope = sorafs_car::taikai_publication::canonical_envelope(
            &manifest.manifest,
            manifest.manifest_hash,
            chunk_store,
            canonical_payload,
            chunking_observer,
        )?;
        let event_label = envelope.event_id.to_string();
        let stream_label = envelope.stream_id.to_string();
        let rendition_label = envelope.rendition_id.to_string();
        let segment_sequence = envelope.segment_sequence;
        let live_edge_drift_ms = envelope.instrumentation.live_edge_drift_ms;
        let car_digest = envelope.ingest.car.car_digest;
        let indexes = envelope.indexes();
        let envelope_bytes = norito::to_bytes(&envelope)
            .map_err(|err| internal_error(format!("failed to encode Taikai envelope: {err}")))?;
        let indexes_json = norito::json::to_json_pretty(&indexes)
            .map_err(|err| internal_error(format!("failed to render Taikai indexes: {err}")))?
            .into_bytes();
        let telemetry = TaikaiTelemetrySample {
            event_id: event_label,
            stream_id: stream_label,
            rendition_id: rendition_label,
            segment_sequence,
            ingest_latency_ms: envelope.instrumentation.encoder_to_ingest_latency_ms,
            live_edge_drift_ms,
        };
        Ok(EnvelopeArtifacts {
            envelope_bytes,
            indexes_json,
            telemetry,
            car_digest,
            ingest: envelope.ingest.clone(),
            envelope,
        })
    }
    pub(crate) fn persist_envelope(
        spool_dir: &Path,
        lane_id: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: &StorageTicketId,
        fingerprint: &ReplayFingerprint,
        bytes: &[u8],
    ) -> io::Result<Option<PathBuf>> {
        persist_artifact(
            spool_dir,
            lane_id,
            epoch,
            sequence,
            storage_ticket,
            fingerprint,
            "taikai-envelope",
            "norito",
            bytes,
            TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES,
        )
    }
    pub(crate) fn persist_indexes(
        spool_dir: &Path,
        lane_id: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: &StorageTicketId,
        fingerprint: &ReplayFingerprint,
        bytes: &[u8],
    ) -> io::Result<Option<PathBuf>> {
        persist_artifact(
            spool_dir,
            lane_id,
            epoch,
            sequence,
            storage_ticket,
            fingerprint,
            "taikai-indexes",
            "json",
            bytes,
            TAIKAI_ANCHOR_INDEXES_MAX_BYTES,
        )
    }
    pub(crate) fn persist_ssm(
        spool_dir: &Path,
        lane_id: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: &StorageTicketId,
        fingerprint: &ReplayFingerprint,
        bytes: &[u8],
    ) -> io::Result<Option<PathBuf>> {
        persist_artifact(
            spool_dir,
            lane_id,
            epoch,
            sequence,
            storage_ticket,
            fingerprint,
            "taikai-ssm",
            "norito",
            bytes,
            TAIKAI_ANCHOR_SSM_MAX_BYTES,
        )
    }
    pub(crate) fn persist_trm(
        spool_dir: &Path,
        lane_id: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: &StorageTicketId,
        fingerprint: &ReplayFingerprint,
        bytes: &[u8],
    ) -> io::Result<Option<PathBuf>> {
        persist_artifact(
            spool_dir,
            lane_id,
            epoch,
            sequence,
            storage_ticket,
            fingerprint,
            "taikai-trm",
            "norito",
            bytes,
            TAIKAI_ANCHOR_TRM_MAX_BYTES,
        )
    }
    /// Require the exact TRM artifact staged for one interrupted ingest.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn validate_existing_trm_retry_artifact(
        spool_dir: &Path,
        lane_id: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: &StorageTicketId,
        fingerprint: &ReplayFingerprint,
        bytes: &[u8],
    ) -> io::Result<()> {
        ensure_taikai_artifact_size("taikai-trm", bytes.len(), TAIKAI_ANCHOR_TRM_MAX_BYTES)?;
        if spool_dir.as_os_str().is_empty() {
            return Err(io::Error::new(
                ErrorKind::NotFound,
                "exact Taikai routing manifest retry artifact is unavailable without a spool directory",
            ));
        }
        let base_id =
            taikai_artifact_base_id(lane_id, epoch, sequence, storage_ticket, fingerprint);
        let path = spool_dir
            .join(TAIKAI_SPOOL_SUBDIR)
            .join(format!("taikai-trm-{base_id}.norito"));
        match existing_taikai_artifact_path_if_matching(&path, bytes, "taikai-trm")? {
            Some(_) => Ok(()),
            None => Err(io::Error::new(
                ErrorKind::NotFound,
                format!(
                    "exact Taikai routing manifest retry artifact is missing: {}",
                    path.display()
                ),
            )),
        }
    }
    /// Reject a second DA request for a closed position before assigning a ticket.
    /// An exact completed retry is resolved by its original signed scope instead.
    pub(crate) fn require_open_segment(
        root: &Path,
        alias: &TaikaiAliasBinding,
        sequence: u64,
    ) -> Result<(), (StatusCode, String)> {
        // This is only a preflight. Read the atomically installed floor without
        // creating a spool or racing the checkpoint writer for an exclusive lock.
        // Publication repeats the check under that lock after pending recovery.
        let spool = root.join(TAIKAI_SPOOL_SUBDIR);
        if let Err(error) = validate_taikai_spool_dir_no_follow(&spool) {
            if error.kind() == ErrorKind::NotFound {
                return Ok(());
            }
            return Err(internal_error(error.to_string()));
        }
        let path = lineage_record_path(&spool, &alias_slug(&alias.namespace, &alias.name));
        let prior = read_lineage_record(&path).map_err(|err| internal_error(err.to_string()))?;
        if let Some(record) = &prior {
            validate_lineage_alias(record, &alias.namespace, &alias.name, &path)
                .map_err(|err| internal_error(err.to_string()))?;
        }
        TrmLineageGuard::require_open_sequence(prior.as_ref(), sequence)
            .map_err(|err| (StatusCode::CONFLICT, err.to_string()))
    }

    /// Install coverage only after the producer has signed the operator's pin scope.
    /// A completed anchor may already have retired its input artifacts on exact replay.
    pub(crate) fn publish_segment(
        spool_dir: &Path,
        scope: &DaPinScopeV1,
        metadata: &ExtraMetadata,
        receipt_log: &DaReceiptLog,
        telemetry: &MaybeTelemetry,
        cluster_label: &str,
    ) -> io::Result<()> {
        let invalid = |(_, msg): (StatusCode, String)| io::Error::new(ErrorKind::InvalidData, msg);
        let submitted = metadata
            .items
            .iter()
            .find(|entry| entry.key == META_TAIKAI_SSM)
            .ok_or_else(|| {
                io::Error::new(ErrorKind::InvalidData, "missing Taikai signing manifest")
            })?;
        let checkpoint = metadata
            .items
            .iter()
            .find(|entry| entry.key == META_TAIKAI_TRM);
        let (lane_id, epoch, sequence) = (scope.lane_id, scope.epoch, scope.sequence);
        let storage_ticket = &scope.storage_ticket;
        let fingerprint = &ReplayFingerprint::from(*storage_ticket.as_bytes());
        let base_id =
            taikai_artifact_base_id(lane_id, epoch, sequence, storage_ticket, fingerprint);
        let dir = spool_dir.join(TAIKAI_SPOOL_SUBDIR);
        validate_taikai_spool_dir_no_follow(&dir)?;
        let publication = window::Publication::new(
            spool_dir,
            scope,
            &submitted.value,
            checkpoint.map(|entry| entry.value.as_slice()),
        )?;
        let confirmed = publication.confirmed()?;
        let envelope_bytes = match read_regular_taikai_file_bounded(
            &dir.join(format!("taikai-envelope-{base_id}.norito")),
            "Taikai envelope",
            TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES,
        ) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound && confirmed => return Ok(()),
            Err(error) => return Err(error),
        };
        let envelope: TaikaiSegmentEnvelopeV1 = decode_from_bytes(&envelope_bytes)
            .map_err(|err| io::Error::new(ErrorKind::InvalidData, err.to_string()))?;
        let ssm = read_regular_taikai_file_bounded(
            &dir.join(format!("taikai-ssm-{base_id}.norito")),
            "Taikai signing manifest",
            TAIKAI_ANCHOR_SSM_MAX_BYTES,
        )?;
        let authenticated = validate_taikai_ssm(
            &ssm,
            (
                &envelope.ingest.manifest_hash,
                &envelope.ingest.car.car_digest,
            ),
            &envelope_bytes,
            envelope.segment_sequence,
        )
        .map_err(|(_, msg)| io::Error::new(ErrorKind::InvalidData, msg))?;
        if ssm != submitted.value
            || authenticated.publisher_account != scope.owner
            || scope.manifest_hash.as_bytes() != envelope.ingest.manifest_hash.as_bytes()
            || &envelope.ingest.storage_ticket != storage_ticket
        {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "spooled Taikai envelope differs from the paid pin scope",
            ));
        }
        if let Some(trm) = checkpoint {
            validate_existing_trm_retry_artifact(
                spool_dir,
                lane_id,
                epoch,
                sequence,
                storage_ticket,
                fingerprint,
                &trm.value,
            )?;
        }
        if confirmed {
            // A crash can leave the pin confirmed but the delivery marker absent.
            // Never recreate a retired slot or advance the lineage on this path.
            return persist_anchor_ready(
                spool_dir,
                lane_id,
                epoch,
                sequence,
                storage_ticket,
                fingerprint,
                checkpoint.is_some(),
            )
            .map(drop);
        }
        let mut guard = TrmLineageGuard::new(spool_dir, &authenticated.alias_binding)
            .map_err(invalid)?
            .ok_or_else(|| {
                io::Error::new(ErrorKind::InvalidData, "missing durable Taikai spool")
            })?;
        guard.recover_pending(receipt_log).map_err(invalid)?;
        if let Some(trm) = checkpoint {
            let routing: TaikaiRoutingManifestV1 = decode_from_bytes(&trm.value)
                .map_err(|err| io::Error::new(ErrorKind::InvalidData, err.to_string()))?;
            if routing.alias_binding != authenticated.alias_binding {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "routing checkpoint belongs to a different stream",
                ));
            }
            let digest = hex::encode(blake3_hash(&trm.value).as_bytes());
            let validation = guard
                .validate_ingest_retry(
                    &routing,
                    &digest,
                    lane_id,
                    epoch,
                    sequence,
                    storage_ticket,
                    fingerprint,
                    &trm.value,
                )
                .map_err(invalid)?;
            // A competing fragment may have won the slot after the initial
            // preflight. Freeze and check all coverage before staging lineage.
            window::validate_window(spool_dir, &routing, &envelope)?;
            window::store_segment(spool_dir, &authenticated.alias_binding, &envelope)?;
            if validation.records_alias_rotation() {
                guard
                    .persist_lineage_hint(lane_id, epoch, sequence, storage_ticket, fingerprint)
                    .map_err(invalid)?;
                guard
                    .stage_ingest(
                        routing.segment_window,
                        &digest,
                        lane_id,
                        epoch,
                        sequence,
                        storage_ticket,
                        fingerprint,
                    )
                    .map_err(invalid)?;
                guard.recover_pending(receipt_log).map_err(invalid)?;
                record_taikai_alias_rotation_event(telemetry, cluster_label, &routing, &digest);
            }
        } else {
            TrmLineageGuard::require_open_sequence(
                guard.previous.as_ref(),
                envelope.segment_sequence,
            )?;
            window::store_segment(spool_dir, &authenticated.alias_binding, &envelope)?;
        }
        publication.commit()?;
        persist_anchor_ready(
            spool_dir,
            lane_id,
            epoch,
            sequence,
            storage_ticket,
            fingerprint,
            checkpoint.is_some(),
        )?;
        Ok(())
    }

    pub(crate) fn persist_anchor_ready(
        spool_dir: &Path,
        lane_id: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: &StorageTicketId,
        fingerprint: &ReplayFingerprint,
        checkpoint: bool,
    ) -> io::Result<Option<PathBuf>> {
        // Record intent explicitly so loss of the TRM and its hint cannot
        // silently convert a checkpoint to an individual fragment anchor.
        let marker = if checkpoint {
            TAIKAI_ANCHOR_WINDOW_MARKER
        } else {
            TAIKAI_ANCHOR_FRAGMENT_MARKER
        };
        persist_artifact(
            spool_dir,
            lane_id,
            epoch,
            sequence,
            storage_ticket,
            fingerprint,
            "taikai-ready",
            "ok",
            marker,
            marker.len(),
        )
    }
    fn install_artifact_without_overwrite(
        tmp_path: &Path,
        target_path: &Path,
        expected: &[u8],
        prefix: &str,
    ) -> io::Result<()> {
        match fs::hard_link(tmp_path, target_path) {
            Ok(()) => {
                let sync_result = sync_parent_dir(target_path);
                let remove_result = remove_temp_artifact(tmp_path);
                sync_result?;
                remove_result
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                let existing_result =
                    validate_existing_taikai_artifact(target_path, expected, prefix);
                let remove_result = remove_temp_artifact(tmp_path);
                existing_result?;
                remove_result
            }
            Err(err) => {
                remove_temp_artifact(tmp_path)?;
                Err(err)
            }
        }
    }
    fn open_new_private_artifact(path: &Path) -> io::Result<fs::File> {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)
    }
    fn write_temp_artifact(tmp_path: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut file = open_new_private_artifact(tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()
    }
    fn temp_artifact_write_error(tmp_path: &Path, err: io::Error) -> io::Error {
        if err.kind() == ErrorKind::AlreadyExists {
            return err;
        }
        remove_temp_artifact(tmp_path).err().unwrap_or(err)
    }
    fn allocate_artifact_temp_counter(counter: &AtomicU64) -> io::Result<u64> {
        counter
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| io::Error::other("Taikai artifact temp suffix counter exhausted"))
    }
    fn artifact_temp_suffix() -> io::Result<String> {
        let counter = allocate_artifact_temp_counter(&ARTIFACT_TEMP_COUNTER)?;
        Ok(format!("{}-{counter:016x}", std::process::id()))
    }
    fn sync_parent_dir(path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            sync_dir(parent)?;
        }
        Ok(())
    }
    fn remove_temp_artifact(tmp_path: &Path) -> io::Result<()> {
        match fs::remove_file(tmp_path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(err) => Err(io::Error::new(
                err.kind(),
                format!(
                    "failed to remove Taikai temp artifact {}: {err}",
                    tmp_path.display()
                ),
            )),
        }
    }
    #[cfg(test)]
    #[test]
    fn closed_sequences_stay_closed_after_restart_without_slot_files() {
        let dir = tempfile::tempdir().unwrap();
        let alias = TaikaiAliasBinding {
            namespace: "taikai".into(),
            name: "recorded".into(),
            proof: vec![1],
        };
        require_open_segment(dir.path(), &alias, 0).unwrap();
        assert!(!dir.path().join(TAIKAI_SPOOL_SUBDIR).exists());
        {
            let mut guard = TrmLineageGuard::new(dir.path(), &alias).unwrap().unwrap();
            guard
                .commit(TaikaiSegmentWindow::new(0, 19), &"01".repeat(32))
                .unwrap();
        }
        for sequence in [0, 1, 19] {
            assert_eq!(
                require_open_segment(dir.path(), &alias, sequence)
                    .unwrap_err()
                    .0,
                StatusCode::CONFLICT
            );
        }
        require_open_segment(dir.path(), &alias, 20).unwrap();
        let mut other = alias;
        other.name.push('2');
        require_open_segment(dir.path(), &other, 0).unwrap();
    }

    #[cfg(test)]
    mod temp_cleanup_tests {
        use super::*;
        use tempfile::tempdir;
        #[test]
        fn taikai_temp_artifact_cleanup_reports_unremovable_path() {
            let dir = tempdir().expect("tempdir");
            let tmp_path = dir.path().join(".taikai.tmp");
            fs::create_dir(&tmp_path).expect("block temp cleanup");
            let err = remove_temp_artifact(&tmp_path).expect_err("directory cleanup should fail");
            assert!(
                err.to_string()
                    .contains("failed to remove Taikai temp artifact"),
                "unexpected error: {err}"
            );
            assert!(
                tmp_path.is_dir(),
                "failed cleanup should leave temp path visible for operator repair"
            );
        }
        #[test]
        fn taikai_temp_artifact_write_rejects_existing_path_without_truncating() {
            let dir = tempdir().expect("tempdir");
            let tmp_path = dir.path().join(".taikai.tmp");
            fs::write(&tmp_path, b"existing").expect("seed temp artifact");
            let err = write_temp_artifact(&tmp_path, b"replacement")
                .expect_err("existing temp artifact should not be overwritten");
            assert_eq!(err.kind(), ErrorKind::AlreadyExists);
            assert_eq!(
                fs::read(&tmp_path).expect("read existing temp artifact"),
                b"existing"
            );
            let err =
                temp_artifact_write_error(&tmp_path, io::Error::from(ErrorKind::AlreadyExists));
            assert_eq!(err.kind(), ErrorKind::AlreadyExists);
            assert_eq!(
                fs::read(&tmp_path).expect("read existing temp artifact after cleanup helper"),
                b"existing"
            );
        }
        #[cfg(unix)]
        #[test]
        fn taikai_temp_artifact_write_uses_owner_only_permissions() {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempdir().expect("tempdir");
            let tmp_path = dir.path().join(".taikai.tmp");
            write_temp_artifact(&tmp_path, b"sensitive Taikai artifact")
                .expect("write owner-only temp artifact");
            let mode = fs::metadata(&tmp_path)
                .expect("inspect temp artifact")
                .permissions()
                .mode();
            assert_eq!(
                mode & 0o077,
                0,
                "Taikai temp artifact must not grant group or world access"
            );
        }
        #[test]
        fn taikai_temp_artifact_counter_rejects_exhaustion_without_wrapping() {
            let counter = AtomicU64::new(u64::MAX);
            let err = allocate_artifact_temp_counter(&counter)
                .expect_err("exhausted temp counter must reject");
            assert_eq!(err.kind(), ErrorKind::Other);
            assert!(
                err.to_string().contains("temp suffix counter exhausted"),
                "unexpected error: {err}"
            );
            assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
        }
        #[test]
        fn taikai_temp_artifact_counter_allocates_pre_exhaustion_suffix_once() {
            let counter = AtomicU64::new(u64::MAX - 1);
            let suffix = allocate_artifact_temp_counter(&counter)
                .expect("last non-exhausted temp counter should allocate");
            assert_eq!(suffix, u64::MAX - 1);
            assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
            assert!(
                allocate_artifact_temp_counter(&counter).is_err(),
                "counter must fail closed once exhausted"
            );
            assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
        }
        #[test]
        fn taikai_read_revalidation_rejects_length_change() {
            let dir = tempdir().expect("tempdir");
            let path = dir.path().join("taikai-artifact.norito");
            fs::write(&path, b"old-artifact").expect("seed artifact");
            let file = fs::File::open(&path).expect("open original artifact");
            let original =
                secure_file_metadata::from_file(&file).expect("inspect original artifact");
            fs::write(&path, b"replacement-artifact").expect("replace artifact");
            let err = revalidate_regular_taikai_read(
                &path,
                &file,
                &original,
                b"old-artifact".len(),
                "Taikai artifact test",
            )
            .expect_err("changed artifact length must reject");
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(
                err.to_string().contains("changed while reading"),
                "unexpected error: {err}"
            );
        }
        #[cfg(unix)]
        #[test]
        fn taikai_read_revalidation_rejects_symlink_replacement() {
            use std::os::unix::fs::symlink;
            let dir = tempdir().expect("tempdir");
            let path = dir.path().join("taikai-artifact.norito");
            fs::write(&path, b"old-artifact").expect("seed artifact");
            let file = fs::File::open(&path).expect("open original artifact");
            let original =
                secure_file_metadata::from_file(&file).expect("inspect original artifact");
            let target = dir.path().join("artifact-target.norito");
            fs::write(&target, b"old-artifact").expect("write symlink target");
            fs::remove_file(&path).expect("remove original artifact");
            symlink(&target, &path).expect("replace artifact with symlink");
            revalidate_regular_taikai_read(
                &path,
                &file,
                &original,
                b"old-artifact".len(),
                "Taikai artifact test",
            )
            .expect_err("symlink replacement must reject");
            assert!(
                fs::symlink_metadata(&path)
                    .expect("inspect symlink")
                    .file_type()
                    .is_symlink(),
                "failed revalidation should leave symlink visible"
            );
            assert!(target.exists(), "symlink target should not be removed");
        }
        #[test]
        fn taikai_install_artifact_reports_temp_cleanup_failure_after_link_error() {
            let dir = tempdir().expect("tempdir");
            let tmp_path = dir.path().join(".taikai.tmp");
            let target_path = dir.path().join("taikai-target.norito");
            fs::create_dir(&tmp_path).expect("block temp cleanup");
            let err =
                install_artifact_without_overwrite(&tmp_path, &target_path, b"expected", "taikai")
                    .expect_err("directory temp artifact should fail cleanup");
            assert!(
                err.to_string()
                    .contains("failed to remove Taikai temp artifact"),
                "unexpected error: {err}"
            );
            assert!(
                tmp_path.is_dir(),
                "failed cleanup should leave temp path visible for operator repair"
            );
            assert!(
                !target_path.exists(),
                "failed hard-link install must not create the target artifact"
            );
        }
        #[cfg(unix)]
        #[test]
        fn taikai_existing_artifact_rejects_target_symlink() {
            use std::os::unix::fs::symlink;
            let dir = tempdir().expect("tempdir");
            let target = dir.path().join("artifact-target.norito");
            fs::write(&target, b"expected").expect("write symlink target");
            let path = dir.path().join("taikai-envelope-test.norito");
            symlink(&target, &path).expect("create Taikai artifact symlink");
            let err = existing_taikai_artifact_path_if_matching(&path, b"expected", "taikai")
                .expect_err("symlinked existing artifact must reject");
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(
                fs::symlink_metadata(&path)
                    .expect("inspect symlink")
                    .file_type()
                    .is_symlink(),
                "failed comparison should leave symlink visible"
            );
            assert!(target.exists(), "symlink target should not be removed");
        }
        #[cfg(unix)]
        #[test]
        fn taikai_install_artifact_rejects_existing_target_symlink() {
            use std::os::unix::fs::symlink;
            let dir = tempdir().expect("tempdir");
            let tmp_path = dir.path().join(".taikai.tmp");
            fs::write(&tmp_path, b"expected").expect("write temp artifact");
            let target = dir.path().join("artifact-target.norito");
            fs::write(&target, b"expected").expect("write symlink target");
            let target_path = dir.path().join("taikai-envelope-test.norito");
            symlink(&target, &target_path).expect("create Taikai artifact symlink");
            let err =
                install_artifact_without_overwrite(&tmp_path, &target_path, b"expected", "taikai")
                    .expect_err("existing artifact symlink must reject install");
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(
                !tmp_path.exists(),
                "failed idempotent comparison should still clean the temp artifact"
            );
            assert!(
                fs::symlink_metadata(&target_path)
                    .expect("inspect symlink")
                    .file_type()
                    .is_symlink(),
                "failed install should leave existing symlink visible"
            );
            assert!(target.exists(), "symlink target should not be removed");
        }
        #[cfg(unix)]
        #[test]
        fn taikai_anchor_request_capture_rejects_symlink() {
            use std::os::unix::fs::symlink;
            let dir = tempdir().expect("tempdir");
            let target = dir.path().join("request-target.json");
            fs::write(&target, b"expected").expect("write symlink target");
            let request_path = dir.path().join("taikai-anchor-request-test.json");
            symlink(&target, &request_path).expect("create anchor request symlink");
            let err = validate_existing_anchor_request_capture(&request_path, b"expected")
                .expect_err("symlinked anchor request capture must reject");
            assert_eq!(err.kind(), ErrorKind::AlreadyExists);
            assert!(
                fs::symlink_metadata(&request_path)
                    .expect("inspect symlink")
                    .file_type()
                    .is_symlink(),
                "failed validation should leave request symlink visible"
            );
            assert!(target.exists(), "symlink target should not be removed");
        }
    }
    fn existing_taikai_artifact_path_if_matching(
        target_path: &Path,
        expected: &[u8],
        prefix: &str,
    ) -> io::Result<Option<PathBuf>> {
        let metadata = match fs::symlink_metadata(target_path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        if !metadata.file_type().is_file() {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "Taikai artifact {prefix} already exists at {} but is not a regular file",
                    target_path.display()
                ),
            ));
        }
        let label = format!("Taikai artifact {prefix}");
        let expected_len = u64::try_from(expected.len()).unwrap_or(u64::MAX);
        if metadata.len() != expected_len {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "Taikai artifact {prefix} already exists at {} with different bytes",
                    target_path.display()
                ),
            ));
        }
        let existing = read_regular_taikai_file_bounded(target_path, &label, expected.len())?;
        if existing == expected {
            Ok(Some(target_path.to_path_buf()))
        } else {
            Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "Taikai artifact {prefix} already exists at {} with different bytes",
                    target_path.display()
                ),
            ))
        }
    }
    fn validate_existing_taikai_artifact(
        target_path: &Path,
        expected: &[u8],
        prefix: &str,
    ) -> io::Result<()> {
        match existing_taikai_artifact_path_if_matching(target_path, expected, prefix)? {
            Some(_) => Ok(()),
            None => Err(io::Error::new(
                ErrorKind::NotFound,
                format!(
                    "Taikai artifact {prefix} disappeared before idempotent comparison at {}",
                    target_path.display()
                ),
            )),
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn persist_artifact(
        spool_dir: &Path,
        lane_id: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: &StorageTicketId,
        fingerprint: &ReplayFingerprint,
        prefix: &str,
        extension: &str,
        bytes: &[u8],
        maximum: usize,
    ) -> io::Result<Option<PathBuf>> {
        ensure_taikai_artifact_size(prefix, bytes.len(), maximum)?;
        if spool_dir.as_os_str().is_empty() {
            return Ok(None);
        }
        let base_dir = spool_dir.join(TAIKAI_SPOOL_SUBDIR);
        create_taikai_spool_dir_no_follow(&base_dir)?;
        let lane = lane_id.as_u32();
        let ticket_hex = hex::encode(storage_ticket.as_ref());
        let fingerprint_hex = hex::encode(fingerprint.as_bytes());
        let file_name = format!(
            "{prefix}-{lane:08x}-{epoch:016x}-{sequence:016x}-{ticket_hex}-{fingerprint_hex}.{extension}"
        );
        let target_path = base_dir.join(&file_name);
        let base_id =
            taikai_artifact_base_id(lane_id, epoch, sequence, storage_ticket, fingerprint);
        let sentinel_path = base_dir.join(format!(
            "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{base_id}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}"
        ));
        match fs::symlink_metadata(&sentinel_path) {
            // Only the anchor worker has the governed public key required to
            // authenticate this receipt. A regular file here is therefore
            // not sufficient evidence that the ingest was acknowledged: keep
            // materializing the replay so the worker can either verify and
            // retire it or quarantine the invalid receipt and upload it.
            Ok(metadata) if metadata.file_type().is_file() => {}
            Ok(_) => {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    format!(
                        "Taikai anchor sentinel is not a regular file: {}",
                        sentinel_path.display()
                    ),
                ));
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        if prefix != "taikai-envelope" && prefix != TAIKAI_LINEAGE_HINT_PREFIX {
            let envelope_path = base_dir.join(format!("taikai-envelope-{base_id}.norito"));
            match fs::symlink_metadata(&envelope_path) {
                Ok(metadata) if metadata.file_type().is_file() => {}
                Ok(_) => {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        format!(
                            "Taikai envelope is not a regular file: {}",
                            envelope_path.display()
                        ),
                    ));
                }
                Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
                Err(err) => return Err(err),
            }
        }
        if let Some(path) = existing_taikai_artifact_path_if_matching(&target_path, bytes, prefix)?
        {
            return Ok(Some(path));
        }
        let tmp_name = format!(
            ".{prefix}-{lane:08x}-{epoch:016x}-{sequence:016x}-{ticket_hex}-{fingerprint_hex}.tmp-{}",
            artifact_temp_suffix()?
        );
        let tmp_path = base_dir.join(tmp_name);
        match write_temp_artifact(&tmp_path, bytes) {
            Ok(()) => {}
            Err(err) => return Err(temp_artifact_write_error(&tmp_path, err)),
        }
        install_artifact_without_overwrite(&tmp_path, &target_path, bytes, prefix)?;
        debug!(
            path = ?target_path,
            lane = lane,
            epoch,
            sequence,
            ticket = %ticket_hex,
            kind = prefix,
            "queued Taikai artefact for anchoring"
        );
        Ok(Some(target_path))
    }
    fn taikai_artifact_base_id(
        lane_id: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: &StorageTicketId,
        fingerprint: &ReplayFingerprint,
    ) -> String {
        format!(
            "{lane:08x}-{epoch:016x}-{sequence:016x}-{ticket_hex}-{fingerprint_hex}",
            lane = lane_id.as_u32(),
            ticket_hex = hex::encode(storage_ticket.as_ref()),
            fingerprint_hex = hex::encode(fingerprint.as_bytes()),
        )
    }
    pub(crate) use sorafs_car::taikai_publication::{
        bad_request, internal_error, parse_name, parse_u64_metadata,
    };
    pub(crate) fn take_ssm_entry(
        metadata: &mut ExtraMetadata,
    ) -> Result<Option<Vec<u8>>, (StatusCode, String)> {
        let mut matching = metadata
            .items
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.key == META_TAIKAI_SSM);
        if let Some((index, _)) = matching.next() {
            if matching.next().is_some() {
                return Err(bad_request(
                    META_TAIKAI_SSM,
                    "metadata entry must appear at most once",
                ));
            }
            let entry = metadata.items.remove(index);
            validate_metadata_entry(&entry)
                .map_err(|message| bad_request(META_TAIKAI_SSM, message))?;
            ensure_taikai_artifact_size(
                "Taikai signing manifest",
                entry.value.len(),
                TAIKAI_ANCHOR_SSM_MAX_BYTES,
            )
            .map_err(|err| bad_request(META_TAIKAI_SSM, err.to_string()))?;
            return Ok(Some(entry.value));
        }
        Ok(None)
    }
    pub(crate) fn take_trm_entry(
        metadata: &mut ExtraMetadata,
    ) -> Result<Option<Vec<u8>>, (StatusCode, String)> {
        let mut matching = metadata
            .items
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.key == META_TAIKAI_TRM);
        if let Some((index, _)) = matching.next() {
            if matching.next().is_some() {
                return Err(bad_request(
                    META_TAIKAI_TRM,
                    "metadata entry must appear at most once",
                ));
            }
            let entry = metadata.items.remove(index);
            validate_metadata_entry(&entry)
                .map_err(|message| bad_request(META_TAIKAI_TRM, message))?;
            ensure_taikai_artifact_size(
                "Taikai routing manifest",
                entry.value.len(),
                TAIKAI_ANCHOR_TRM_MAX_BYTES,
            )
            .map_err(|err| bad_request(META_TAIKAI_TRM, err.to_string()))?;
            return Ok(Some(entry.value));
        }
        Ok(None)
    }
    /// Validate and start the configured Taikai anchor worker.
    pub async fn spawn_anchor_worker(
        manifest_store_dir: PathBuf,
        anchor_cfg: DaTaikaiAnchor,
        shutdown: ShutdownSignal,
    ) -> Result<tokio::task::JoinHandle<crate::ToriiCriticalWorkerExit>, String> {
        if anchor_cfg.poll_interval.is_zero() {
            return Err("Taikai anchor poll interval must be greater than zero".to_owned());
        }
        let poll_interval = anchor_cfg.poll_interval;
        let spool_dir = manifest_store_dir.join(TAIKAI_SPOOL_SUBDIR);
        let sender = HttpAnchorSender::new(anchor_cfg.request_timeout)
            .map_err(|err| format!("failed to initialise Taikai anchor HTTP client: {err}"))?;
        create_taikai_spool_dir_no_follow_async(&spool_dir).await?;
        let worker_shutdown = shutdown.clone();
        Ok(tokio::spawn(async move {
            run_anchor_worker(spool_dir, anchor_cfg, sender, shutdown, poll_interval).await;
            if worker_shutdown.is_sent() {
                crate::ToriiCriticalWorkerExit::StoppedByShutdown
            } else {
                crate::ToriiCriticalWorkerExit::UnexpectedExit
            }
        }))
    }
    use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
    use tokio::{
        fs as async_fs,
        time::{MissedTickBehavior, interval},
    };
    pub(in crate::da) struct HttpAnchorSender {
        client: Client,
    }
    impl HttpAnchorSender {
        pub(in crate::da) fn new(request_timeout: Duration) -> Result<Self, reqwest::Error> {
            Ok(Self {
                client: Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(request_timeout)
                    .build()?,
            })
        }
    }
    pub(crate) type AnchorSendError = Box<dyn std::error::Error + Send + Sync + 'static>;
    #[async_trait]
    pub(crate) trait AnchorSender: Send + Sync {
        async fn send(
            &self,
            endpoint: &reqwest::Url,
            body: &str,
            api_token: Option<&str>,
        ) -> Result<Vec<u8>, AnchorSendError>;
    }
    #[async_trait]
    impl AnchorSender for HttpAnchorSender {
        async fn send(
            &self,
            endpoint: &reqwest::Url,
            body: &str,
            api_token: Option<&str>,
        ) -> Result<Vec<u8>, AnchorSendError> {
            let mut request = self
                .client
                .post(endpoint.clone())
                .header("content-type", "application/json");
            if let Some(token) = api_token {
                request = request.header("authorization", token);
            }
            let mut response = request.body(body.to_owned()).send().await?;
            if !response.status().is_success() {
                return Err(format!("anchor returned HTTP {}", response.status()).into());
            }
            crate::read_reqwest_response_body_bounded(
                &mut response,
                TAIKAI_ANCHOR_RESPONSE_MAX_BYTES,
                "Taikai anchor receipt",
            )
            .await
            .map_err(Into::into)
        }
    }
    pub(crate) struct PendingUpload {
        base_id: String,
        body: String,
        sentinel_path: PathBuf,
        checkpoint: bool,
    }
    #[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
    struct PendingEnvelope {
        file_name: String,
        base_id: String,
        envelope_path: PathBuf,
    }
    /// One finite scan of the upload queue. A failing upload is eligible again
    /// on the next poll, while new arrivals cannot extend the scan forever.
    #[derive(Default)]
    struct AnchorSweep {
        after: Option<String>,
        through: Option<String>,
        first_error: Option<String>,
    }
    #[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
    struct AnchorAckRecord {
        acknowledged_unix_secs: u64,
        base_id: String,
        request_digest: [u8; 32],
        marker_digest: [u8; 32],
    }
    impl AnchorAckRecord {
        fn verified(receipt: TaikaiAnchorReceiptV1, marker: &[u8]) -> Self {
            Self {
                acknowledged_unix_secs: receipt.body.acknowledged_unix_secs,
                base_id: receipt.body.base_id,
                request_digest: receipt.body.request_digest,
                marker_digest: *blake3_hash(marker).as_bytes(),
            }
        }
    }
    impl PendingUpload {
        #[cfg(test)]
        pub(crate) fn base_id(&self) -> &str {
            &self.base_id
        }
        #[cfg(test)]
        pub(crate) fn body(&self) -> &str {
            &self.body
        }
    }
    fn persist_anchor_request_capture(
        spool_dir: &Path,
        base_id: &str,
        body: &str,
    ) -> io::Result<()> {
        ensure_taikai_artifact_size(
            "Taikai anchor request payload",
            body.len(),
            TAIKAI_ANCHOR_REQUEST_MAX_BYTES,
        )?;
        let request_path = spool_dir.join(format!(
            "{TAIKAI_ANCHOR_REQUEST_PREFIX}{base_id}{TAIKAI_ANCHOR_REQUEST_SUFFIX}"
        ));
        // Exact retries already have a durable capture. Avoid an unnecessary
        // staging file and sync while still rejecting any byte mismatch.
        match fs::symlink_metadata(&request_path) {
            Ok(_) => {
                return validate_existing_anchor_request_capture(&request_path, body.as_bytes());
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        let Some(name) = request_path.file_name().and_then(|name| name.to_str()) else {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "Taikai anchor request capture path is not valid UTF-8: {}",
                    request_path.display()
                ),
            ));
        };
        let tmp_path =
            request_path.with_file_name(format!(".{name}.tmp-{}", artifact_temp_suffix()?));
        match write_temp_artifact(&tmp_path, body.as_bytes()) {
            Ok(()) => {}
            Err(err) => return Err(temp_artifact_write_error(&tmp_path, err)),
        }
        install_anchor_request_capture(&tmp_path, &request_path, body.as_bytes())
    }
    fn install_anchor_request_capture(
        tmp_path: &Path,
        request_path: &Path,
        expected: &[u8],
    ) -> io::Result<()> {
        match fs::hard_link(tmp_path, request_path) {
            Ok(()) => {
                let sync_result = sync_parent_dir(request_path);
                let remove_result = remove_temp_artifact(tmp_path);
                sync_result?;
                remove_result
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                let existing_result =
                    validate_existing_anchor_request_capture(request_path, expected);
                let remove_result = remove_temp_artifact(tmp_path);
                existing_result?;
                remove_result
            }
            Err(err) => {
                remove_temp_artifact(tmp_path)?;
                Err(err)
            }
        }
    }
    fn validate_existing_anchor_request_capture(
        request_path: &Path,
        expected: &[u8],
    ) -> io::Result<()> {
        let metadata = fs::symlink_metadata(request_path)?;
        if !metadata.file_type().is_file() {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                format!(
                    "Taikai anchor request capture path is not a file: {}",
                    request_path.display()
                ),
            ));
        }
        let expected_len = u64::try_from(expected.len()).unwrap_or(u64::MAX);
        if metadata.len() != expected_len {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "Taikai anchor request capture already exists with different contents: {}",
                    request_path.display()
                ),
            ));
        }
        let existing = read_regular_taikai_file_bounded(
            request_path,
            "Taikai anchor request capture",
            expected.len().min(TAIKAI_ANCHOR_REQUEST_MAX_BYTES),
        )?;
        if existing == expected {
            return Ok(());
        }
        Err(io::Error::new(
            ErrorKind::InvalidData,
            format!(
                "Taikai anchor request capture already exists with different contents: {}",
                request_path.display()
            ),
        ))
    }
    fn persist_anchor_sentinel(path: &Path, receipt: &[u8]) -> io::Result<()> {
        ensure_taikai_artifact_size(
            "Taikai anchor sentinel",
            receipt.len(),
            TAIKAI_ANCHOR_SENTINEL_MAX_BYTES,
        )?;
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "Taikai anchor sentinel path is not valid UTF-8: {}",
                    path.display()
                ),
            ));
        };
        let tmp_path = path.with_file_name(format!(".{name}.tmp-{}", artifact_temp_suffix()?));
        match write_temp_artifact(&tmp_path, receipt) {
            Ok(()) => {}
            Err(err) => return Err(temp_artifact_write_error(&tmp_path, err)),
        }
        match fs::hard_link(&tmp_path, path) {
            Ok(()) => {
                let sync_result = sync_parent_dir(path);
                let remove_result = remove_temp_artifact(&tmp_path);
                sync_result?;
                remove_result
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                let existing_result = validate_existing_anchor_sentinel(path, receipt);
                let remove_result = remove_temp_artifact(&tmp_path);
                existing_result?;
                remove_result
            }
            Err(err) => {
                remove_temp_artifact(&tmp_path)?;
                Err(err)
            }
        }
    }
    fn validate_existing_anchor_sentinel(path: &Path, expected: &[u8]) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.file_type().is_file() {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                format!(
                    "Taikai anchor sentinel path is not a file: {}",
                    path.display()
                ),
            ));
        }
        if metadata.len() != u64::try_from(expected.len()).unwrap_or(u64::MAX) {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "Taikai anchor sentinel already exists with different contents: {}",
                    path.display()
                ),
            ));
        }
        let existing = read_regular_taikai_file_bounded(
            path,
            "Taikai anchor sentinel",
            expected.len().min(TAIKAI_ANCHOR_SENTINEL_MAX_BYTES),
        )?;
        if existing == expected {
            return Ok(());
        }
        Err(io::Error::new(
            ErrorKind::InvalidData,
            format!(
                "Taikai anchor sentinel already exists with different contents: {}",
                path.display()
            ),
        ))
    }

    fn quarantine_invalid_anchor_sentinel(path: &Path, marker: &[u8]) -> io::Result<PathBuf> {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "Taikai anchor sentinel path is not valid UTF-8: {}",
                    path.display()
                ),
            ));
        };
        // A canonical sentinel name is already close to NAME_MAX. Bind its
        // complete identity with a digest instead of appending another digest
        // to the original name and making recovery fail with ENAMETOOLONG.
        let name_digest = hex::encode(blake3_hash(name.as_bytes()).as_bytes());
        let digest = hex::encode(blake3_hash(marker).as_bytes());
        let quarantine_path = path.with_file_name(format!(
            "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{name_digest}{TAIKAI_ANCHOR_INVALID_SUFFIX}-{digest}"
        ));
        match fs::hard_link(path, &quarantine_path) {
            Ok(()) => sync_parent_dir(&quarantine_path)?,
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                validate_existing_anchor_sentinel(&quarantine_path, marker)?;
            }
            Err(err) => return Err(err),
        }
        fs::remove_file(path)?;
        sync_parent_dir(path)?;
        Ok(quarantine_path)
    }

    /// Prune only the slots named by a signed checkpoint, and only behind a
    /// durable lineage boundary. A retry after partial cleanup skips absent slots.
    fn retire_sealed_slots(
        spool: &Path,
        base_id: &str,
        key: &iroha_crypto::PublicKey,
    ) -> io::Result<()> {
        let trm_path = spool.join(format!("taikai-trm-{base_id}.norito"));
        let trm_bytes = match read_regular_taikai_file_bounded(
            &trm_path,
            "Taikai routing manifest",
            TAIKAI_ANCHOR_TRM_MAX_BYTES,
        ) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        let request = read_regular_taikai_file_bounded(
            &spool.join(format!(
                "{TAIKAI_ANCHOR_REQUEST_PREFIX}{base_id}{TAIKAI_ANCHOR_REQUEST_SUFFIX}"
            )),
            "Taikai anchor request",
            TAIKAI_ANCHOR_REQUEST_MAX_BYTES,
        )?;
        let ack = read_regular_taikai_file_bounded(
            &spool.join(format!(
                "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{base_id}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}"
            )),
            "Taikai anchor receipt",
            TAIKAI_ANCHOR_SENTINEL_MAX_BYTES,
        )?;
        let invalid = |msg: String| io::Error::new(ErrorKind::InvalidData, msg);
        validate_anchor_receipt(&ack, base_id, &request, key).map_err(invalid)?;
        let payload: Value = json::from_slice(&request).map_err(|err| invalid(err.to_string()))?;
        if payload.get("trm_base64").and_then(Value::as_str)
            != Some(BASE64.encode(&trm_bytes).as_str())
        {
            return Err(invalid(
                "Taikai routing checkpoint differs from acknowledged bytes".into(),
            ));
        }
        let trm: TaikaiRoutingManifestV1 =
            decode_from_bytes(&trm_bytes).map_err(|err| invalid(err.to_string()))?;
        let root = spool
            .parent()
            .ok_or_else(|| invalid("missing DA spool parent".into()))?;
        let guard =
            TrmLineageGuard::new(root, &trm.alias_binding).map_err(|(_, msg)| invalid(msg))?;
        let Some(committed) = guard.as_ref().and_then(|guard| guard.previous.as_ref()) else {
            return Ok(());
        };
        if committed.window_end_sequence < trm.segment_window.end_sequence {
            return Err(invalid(
                "Taikai routing checkpoint exceeds the published lineage".into(),
            ));
        }
        if committed.window_end_sequence == trm.segment_window.end_sequence
            && committed.manifest_digest_hex != hex::encode(blake3_hash(&trm_bytes).as_bytes())
        {
            return Err(invalid(
                "Taikai routing checkpoint conflicts with the published lineage".into(),
            ));
        }
        // The lineage is monotonic. No writer may ever claim a sequence at
        // or below that floor, so later windows can publish during cleanup.
        drop(guard);
        let seal = payload
            .get("window_seal")
            .ok_or_else(|| invalid("missing acknowledged window seal".into()))?;
        window::retire_window(spool, &trm, seal)
    }

    fn retire_anchored_source_artifacts(
        spool_dir: &Path,
        base_id: &str,
        receipt_public_key: &iroha_crypto::PublicKey,
    ) -> io::Result<()> {
        if unlink_anchored_source_artifacts(spool_dir, base_id, receipt_public_key)? {
            sync_dir(spool_dir)?;
        }
        Ok(())
    }

    /// Caller must sync the directory before pruning any acknowledgements.
    fn unlink_anchored_source_artifacts(
        spool_dir: &Path,
        base_id: &str,
        receipt_public_key: &iroha_crypto::PublicKey,
    ) -> io::Result<bool> {
        if !valid_spool_artifact_base_id(base_id) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!("malformed Taikai spool artifact id `{base_id}`"),
            ));
        }
        retire_sealed_slots(spool_dir, base_id, receipt_public_key)?;
        let mut removed = false;
        for (file_name, label) in anchored_source_artifacts(base_id) {
            removed |= remove_regular_taikai_file_if_present(&spool_dir.join(file_name), label)?;
        }
        Ok(removed)
    }
    fn anchored_source_artifacts(base_id: &str) -> [(String, &'static str); 6] {
        // Remove the envelope last. If cleanup is interrupted, its durable
        // acknowledgement still suppresses delivery and a later scan retries
        // retirement of the remaining companions.
        [
            (
                format!("taikai-indexes-{base_id}.json"),
                "Taikai indexes JSON",
            ),
            (
                format!("taikai-ssm-{base_id}.norito"),
                "Taikai signing manifest",
            ),
            (
                format!("taikai-trm-{base_id}.norito"),
                "Taikai routing manifest",
            ),
            (
                format!("{TAIKAI_LINEAGE_HINT_PREFIX}-{base_id}.json"),
                "Taikai lineage hint JSON",
            ),
            (
                format!("{TAIKAI_ANCHOR_READY_PREFIX}{base_id}{TAIKAI_ANCHOR_READY_SUFFIX}"),
                "Taikai anchor readiness marker",
            ),
            (
                format!("taikai-envelope-{base_id}.norito"),
                "Taikai envelope",
            ),
        ]
    }
    fn remove_regular_taikai_file_if_present(path: &Path, label: &str) -> io::Result<bool> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        };
        if !metadata.file_type().is_file() {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("{label} is not a regular file: {}", path.display()),
            ));
        }
        fs::remove_file(path)?;
        Ok(true)
    }
    async fn run_anchor_worker<S>(
        spool_dir: PathBuf,
        anchor_cfg: DaTaikaiAnchor,
        sender: S,
        shutdown: ShutdownSignal,
        poll_interval: Duration,
    ) where
        S: AnchorSender + 'static,
    {
        let mut ticker = interval(poll_interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                () = shutdown.receive() => break,
                _ = ticker.tick() => {}
            }
            tokio::select! {
                biased;
                () = shutdown.receive() => break,
                result = process_batch(&spool_dir, &anchor_cfg, &sender) => {
                    if let Err(err) = result {
                        iroha_logger::error!(?err, "failed to process Taikai anchor batch");
                    }
                }
            }
        }
    }
    // Spool names are small and fixed-width. Keep a bounded lookahead over
    // names only so a burst does not require a full directory scan per page.
    const ANCHOR_SCAN_LIMIT: usize = 1_024;
    // At most one page of bodies between preparation and delivery, with
    // only one checkpoint POST active. Fragment retries are independent.
    const ANCHOR_PIPELINE_WIDTH: usize = TAIKAI_ANCHOR_BATCH_MAX / 2;
    type AnchorHistory = BinaryHeap<Reverse<AnchorAckRecord>>;

    /// Keep filesystem and signature verification work off the Tokio runtime.
    /// One task handles a complete phase, including the durability barriers.
    async fn anchor_io<T: Send + 'static>(
        phase: &'static str,
        run: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        crate::panic_recovery::join_recoverable(crate::panic_recovery::spawn_blocking_recoverable(
            run,
        ))
        .await
        .map_err(|err| format!("Taikai {phase} worker failed: {err}"))?
    }

    /// Drain the current spool in bounded pages without waiting for a poll
    /// between them. Each selected upload is attempted at most once per sweep.
    ///
    /// A page failure does not prevent independent uploads later in the queue
    /// from advancing. Retain at most one page of diagnostics for the caller.
    pub(crate) async fn process_batch<S>(
        spool_dir: &Path,
        anchor_cfg: &DaTaikaiAnchor,
        sender: &S,
    ) -> Result<(), String>
    where
        S: AnchorSender + ?Sized,
    {
        let mut sweep = AnchorSweep::default();
        let mut history = AnchorHistory::with_capacity(TAIKAI_ANCHOR_ACK_RETENTION_MAX + 1);
        loop {
            let spool = spool_dir.to_owned();
            let key = anchor_cfg.receipt_public_key.clone();
            let pending;
            (sweep, history, pending) = anchor_io("spool scan", move || {
                // Reconstruct trust once per sweep. Fresh deliveries already
                // have authenticated receipts and rotate the same bounded heap.
                if sweep.after.is_none()
                    && let Err(err) = prune_anchor_ack_history(&spool, &key, &mut history)
                {
                    sweep.first_error = Some(format!(
                        "failed to prune Taikai anchor acknowledgements: {err}"
                    ));
                }
                let uploads =
                    collect_pending_envelopes(&spool, &key, &mut sweep, ANCHOR_SCAN_LIMIT)?;
                Ok((sweep, history, uploads))
            })
            .await?;
            let mut queue = pending.into_iter();
            while !queue.as_slice().is_empty() {
                let page = queue.by_ref().take(TAIKAI_ANCHOR_BATCH_MAX).collect();
                if let Err(err) =
                    deliver_anchor_page(spool_dir, anchor_cfg, sender, page, &mut history).await
                {
                    sweep.first_error.get_or_insert(err);
                }
                tokio::task::yield_now().await;
            }
            if sweep.after.is_none() {
                return sweep.first_error.map_or(Ok(()), Err);
            }
        }
    }
    async fn deliver_anchor_page<S: AnchorSender + ?Sized>(
        spool_dir: &Path,
        anchor_cfg: &DaTaikaiAnchor,
        sender: &S,
        pending: Vec<PendingEnvelope>,
        history: &mut AnchorHistory,
    ) -> Result<(), String> {
        use futures::{StreamExt as _, stream};
        let mut processing_errors = Vec::with_capacity(pending.len());
        // Buffered, ordered preparation prevents a large checkpoint from
        // being overtaken by a later checkpoint that was cheaper to load.
        let checkpoint_order = tokio::sync::Mutex::new(());
        let deliveries = stream::iter(pending)
            .map(|candidate| async move {
                let id = candidate.base_id.clone();
                load_pending_upload(spool_dir, candidate)
                    .await
                    .map_err(|err| format!("failed to load Taikai anchor upload `{id}`: {err}"))
            })
            .buffered(ANCHOR_PIPELINE_WIDTH)
            .map(|result| {
                let order = &checkpoint_order;
                async move {
                    let upload = result?;
                    let _guard = if upload.checkpoint {
                        Some(order.lock().await)
                    } else {
                        None
                    };
                    deliver_anchor_upload(spool_dir, anchor_cfg, sender, upload).await
                }
            })
            .buffer_unordered(ANCHOR_PIPELINE_WIDTH);
        futures::pin_mut!(deliveries);
        let mut evicted = Vec::new();
        while let Some(result) = deliveries.next().await {
            match result {
                Ok(record) => retain_anchor_ack(history, record, &mut evicted),
                Err(message) => {
                    iroha_logger::warn!(?message, "failed to process Taikai anchor upload");
                    processing_errors.push(message);
                }
            }
        }
        let spool = spool_dir.to_owned();
        if let Err(err) = anchor_io("acknowledgement cleanup", move || {
            prune_evicted_acks(&spool, evicted)
        })
        .await
        {
            processing_errors.push(err);
        }
        match processing_errors.as_slice() {
            [] => Ok(()),
            [message] => Err(message.clone()),
            messages => Err(format!(
                "failed to process {count} Taikai anchor uploads: {}",
                messages.join("; "),
                count = messages.len()
            )),
        }
    }
    async fn deliver_anchor_upload<S: AnchorSender + ?Sized>(
        spool_dir: &Path,
        anchor_cfg: &DaTaikaiAnchor,
        sender: &S,
        upload: PendingUpload,
    ) -> Result<AnchorAckRecord, String> {
        let PendingUpload {
            base_id,
            body,
            sentinel_path,
            ..
        } = upload;
        let response = sender
            .send(&anchor_cfg.endpoint, &body, anchor_cfg.api_token.as_deref())
            .await
            .map_err(|err| {
                format!("failed to deliver Taikai envelope `{base_id}` to anchor service: {err}")
            })?;
        let key = anchor_cfg.receipt_public_key.clone();
        let spool_dir = spool_dir.to_owned();
        anchor_io("acknowledgement", move || {
            let receipt = validate_anchor_receipt(&response, &base_id, body.as_bytes(), &key)
                .map_err(|err| {
                    format!(
                        "anchor service returned an invalid Taikai receipt for `{base_id}`: {err}"
                    )
                })?;
            let canonical_receipt = json::to_vec(&receipt).map_err(|err| {
                format!("failed to encode verified Taikai anchor receipt for `{base_id}`: {err}")
            })?;
            // A valid response only authorizes retiring the exact capture
            // that went over the wire. Recheck it after the network wait.
            let capture = spool_dir.join(format!(
                "{TAIKAI_ANCHOR_REQUEST_PREFIX}{base_id}{TAIKAI_ANCHOR_REQUEST_SUFFIX}"
            ));
            validate_existing_anchor_request_capture(&capture, body.as_bytes()).map_err(|err| {
                format!("Taikai request capture changed during delivery for `{base_id}`: {err}")
            })?;
            persist_anchor_sentinel(&sentinel_path, &canonical_receipt).map_err(|err| {
                format!(
                    "failed to persist Taikai anchor sentinel `{}`: {err}",
                    sentinel_path.display()
                )
            })?;
            unlink_anchored_source_artifacts(&spool_dir, &base_id, &key).map_err(|err| {
                format!("failed to retire anchored Taikai source artifacts for `{base_id}`: {err}")
            })?;
            Ok(AnchorAckRecord::verified(receipt, &canonical_receipt))
        })
        .await
    }
    /// Collect one deterministic, bounded upload batch for source-coupled tests.
    ///
    /// This adapter remains bounded by [`TAIKAI_ANCHOR_BATCH_MAX`].
    #[cfg(test)]
    pub(crate) async fn collect_pending_uploads(
        spool_dir: &Path,
    ) -> Result<Vec<PendingUpload>, String> {
        let receipt_public_key = test_anchor_receipt_public_key();
        let mut sweep = AnchorSweep::default();
        let pending = collect_pending_envelopes(
            spool_dir,
            &receipt_public_key,
            &mut sweep,
            TAIKAI_ANCHOR_BATCH_MAX,
        )?;
        if let Some(error) = sweep.first_error {
            return Err(error);
        }
        let mut uploads = Vec::with_capacity(pending.len());
        for candidate in pending {
            uploads.push(load_pending_upload(spool_dir, candidate).await?);
        }
        Ok(uploads)
    }
    fn collect_pending_envelopes(
        spool_dir: &Path,
        receipt_public_key: &iroha_crypto::PublicKey,
        sweep: &mut AnchorSweep,
        limit: usize,
    ) -> Result<Vec<PendingEnvelope>, String> {
        let mut earliest = BinaryHeap::<PendingEnvelope>::with_capacity(limit);
        let Some(dir) = open_taikai_spool_dir(spool_dir)? else {
            sweep.after = None;
            return Ok(Vec::new());
        };
        for entry in dir {
            let entry = entry.map_err(|err| {
                format!(
                    "failed to iterate Taikai spool directory `{}`: {err}",
                    spool_dir.display()
                )
            })?;
            let file_name = entry.file_name();
            let file_name = match taikai_envelope_file_name(&file_name) {
                Ok(Some(name)) => name.to_owned(),
                Ok(None) => continue,
                Err(err) => {
                    sweep.first_error.get_or_insert(err);
                    continue;
                }
            };
            let base_id =
                file_name["taikai-envelope-".len()..file_name.len() - ".norito".len()].to_string();
            if !valid_spool_artifact_base_id(base_id.as_str()) {
                sweep.first_error.get_or_insert_with(|| {
                    format!("Taikai envelope has malformed spool artifact id `{base_id}`")
                });
                continue;
            }
            if let Some(after) = &sweep.after {
                if &base_id <= after || sweep.through.as_ref().is_some_and(|end| &base_id > end) {
                    continue;
                }
            } else if sweep.through.as_ref().is_none_or(|end| &base_id > end) {
                sweep.through = Some(base_id.clone());
            }
            // Skip filesystem probes for entries that cannot enter this page.
            if earliest.len() == limit
                && earliest.peek().is_some_and(|last| base_id >= last.base_id)
            {
                continue;
            }
            match anchor_upload_pending(spool_dir, &base_id, receipt_public_key) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(err) => {
                    sweep.first_error.get_or_insert(err);
                    continue;
                }
            }
            if earliest.len() == limit {
                let _ = earliest.pop();
            }
            earliest.push(PendingEnvelope {
                file_name,
                base_id,
                envelope_path: entry.path(),
            });
        }
        sweep.after = earliest
            .peek()
            .filter(|last| {
                earliest.len() == limit
                    && sweep
                        .through
                        .as_ref()
                        .is_some_and(|end| last.base_id < *end)
            })
            .map(|last| last.base_id.clone());
        Ok(earliest.into_sorted_vec())
    }
    fn anchor_upload_pending(
        spool_dir: &Path,
        base_id: &str,
        receipt_public_key: &iroha_crypto::PublicKey,
    ) -> Result<bool, String> {
        let sentinel_path = spool_dir.join(format!(
            "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{base_id}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}"
        ));
        match fs::symlink_metadata(&sentinel_path) {
            Ok(metadata) if !metadata.file_type().is_file() => {
                return Err(format!(
                    "Taikai anchor sentinel `{}` is not a regular file",
                    sentinel_path.display()
                ));
            }
            Ok(_) => {
                if verified_or_quarantined_ack(
                    spool_dir,
                    &sentinel_path,
                    base_id,
                    receipt_public_key,
                )?
                .is_some()
                {
                    retire_anchored_source_artifacts(spool_dir, base_id, receipt_public_key).map_err(|err| {
                        format!("failed to retire acknowledged Taikai source artifacts for `{base_id}`: {err}")
                    })?;
                    return Ok(false);
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "failed to inspect Taikai anchor sentinel `{}`: {err}",
                    sentinel_path.display()
                ));
            }
        }
        let ready_path = spool_dir.join(format!(
            "{TAIKAI_ANCHOR_READY_PREFIX}{base_id}{TAIKAI_ANCHOR_READY_SUFFIX}"
        ));
        Ok(!matches!(
            fs::symlink_metadata(&ready_path),
            Err(ref err) if err.kind() == ErrorKind::NotFound
        ))
    }
    #[cfg(test)]
    fn test_anchor_receipt_public_key() -> iroha_crypto::PublicKey {
        test_anchor_receipt_keypair().public_key().clone()
    }
    #[cfg(test)]
    fn test_anchor_receipt_keypair() -> iroha_crypto::KeyPair {
        iroha_crypto::KeyPair::try_from_seed(vec![0xA7; 32], iroha_crypto::Algorithm::Ed25519)
            .expect("derive deterministic Taikai anchor test key")
    }
    #[cfg(test)]
    fn test_anchor_receipt_bytes(
        base_id: &str,
        request_body: &[u8],
        acknowledged_unix_secs: u64,
    ) -> Vec<u8> {
        let body = TaikaiAnchorReceiptBodyV1 {
            schema: TAIKAI_ANCHOR_RECEIPT_SCHEMA_V1.to_owned(),
            version: TAIKAI_ANCHOR_RECEIPT_VERSION_V1,
            base_id: base_id.to_owned(),
            request_digest: *blake3_hash(request_body).as_bytes(),
            acknowledged_unix_secs,
        };
        let receipt = TaikaiAnchorReceiptV1::try_sign(body, &test_anchor_receipt_keypair())
            .expect("sign deterministic Taikai anchor test receipt");
        json::to_vec(&receipt).expect("encode deterministic Taikai anchor test receipt")
    }
    async fn load_pending_upload(
        spool_dir: &Path,
        candidate: PendingEnvelope,
    ) -> Result<PendingUpload, String> {
        let spool = spool_dir.to_owned();
        anchor_io("request preparation", move || {
            prepare_anchor_request(&spool, candidate)
        })
        .await
    }
    fn prepare_anchor_request(
        spool_dir: &Path,
        candidate: PendingEnvelope,
    ) -> Result<PendingUpload, String> {
        let PendingEnvelope {
            base_id,
            envelope_path,
            ..
        } = candidate;
        let ready_path = spool_dir.join(format!(
            "{TAIKAI_ANCHOR_READY_PREFIX}{base_id}{TAIKAI_ANCHOR_READY_SUFFIX}"
        ));
        let ready_marker = read_anchor_file(
            &ready_path,
            "Taikai anchor readiness marker",
            TAIKAI_ANCHOR_FRAGMENT_MARKER
                .len()
                .max(TAIKAI_ANCHOR_WINDOW_MARKER.len()),
        )?;
        let checkpoint = match ready_marker.as_slice() {
            TAIKAI_ANCHOR_FRAGMENT_MARKER => false,
            TAIKAI_ANCHOR_WINDOW_MARKER => true,
            _ => {
                return Err(format!(
                    "Taikai anchor readiness marker `{}` has invalid contents",
                    ready_path.display()
                ));
            }
        };
        let indexes_name = format!("taikai-indexes-{base_id}.json");
        let indexes_path = spool_dir.join(&indexes_name);
        let ssm_name = format!("taikai-ssm-{base_id}.norito");
        let ssm_path = spool_dir.join(&ssm_name);
        let envelope_bytes = read_anchor_file(
            &envelope_path,
            "Taikai envelope",
            TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES,
        )?;
        let envelope_b64 = BASE64.encode(&envelope_bytes);
        let indexes_bytes = read_anchor_file(
            &indexes_path,
            "Taikai indexes JSON",
            TAIKAI_ANCHOR_INDEXES_MAX_BYTES,
        )?;
        let indexes_value: Value = json::from_slice(&indexes_bytes).map_err(|err| {
            format!(
                "failed to parse Taikai indexes JSON `{}`: {err}",
                indexes_path.display()
            )
        })?;
        drop(indexes_bytes);
        let ssm_bytes = read_anchor_file(
            &ssm_path,
            "Taikai signing manifest",
            TAIKAI_ANCHOR_SSM_MAX_BYTES,
        )?;
        let ssm_b64 = BASE64.encode(ssm_bytes);
        let trm_name = format!("taikai-trm-{base_id}.norito");
        let trm_path = spool_dir.join(&trm_name);
        let trm_bytes = read_optional_anchor_file(
            &trm_path,
            "Taikai routing manifest",
            TAIKAI_ANCHOR_TRM_MAX_BYTES,
        )?;
        let lineage_name = format!("{TAIKAI_LINEAGE_HINT_PREFIX}-{base_id}.json");
        let lineage_path = spool_dir.join(&lineage_name);
        let lineage_value = match read_optional_anchor_file(
            &lineage_path,
            "Taikai lineage hint JSON",
            TAIKAI_ANCHOR_LINEAGE_MAX_BYTES,
        )? {
            Some(bytes) => Some(json::from_slice(&bytes).map_err(|err| {
                format!(
                    "failed to parse Taikai lineage hint JSON `{}`: {err}",
                    lineage_path.display()
                )
            })?),
            None => None,
        };
        let mut payload = Map::new();
        // The receipt authenticates both this identifier and the exact POST
        // body. DA replay coordinates cannot be inferred from media sequence.
        payload.insert("base_id".to_string(), Value::String(base_id.clone()));
        payload.insert("envelope_base64".to_string(), Value::String(envelope_b64));
        payload.insert("indexes".to_string(), indexes_value);
        payload.insert("ssm_base64".to_string(), Value::String(ssm_b64));
        if trm_bytes.is_some() != checkpoint || lineage_value.is_some() != checkpoint {
            return Err(format!(
                "incomplete Taikai checkpoint artifacts for `{base_id}`"
            ));
        }
        if let Some(trm_bytes) = trm_bytes {
            let trm_b64 = BASE64.encode(&trm_bytes);
            let seal = super::window::seal_for_anchor(spool_dir, &trm_bytes, &envelope_bytes)
                .map_err(|err| format!("failed to seal Taikai window for `{base_id}`: {err}"))?;
            payload.insert("window_seal".to_string(), seal);
            payload.insert("trm_base64".to_string(), Value::String(trm_b64));
        }
        if let Some(value) = lineage_value {
            payload.insert("lineage_hint".to_string(), value);
        }
        let payload = Value::Object(payload);
        let body = json::to_string(&payload).map_err(|err| {
            format!("failed to encode Taikai anchor payload for `{base_id}`: {err}")
        })?;
        ensure_taikai_artifact_size(
            "Taikai anchor request payload",
            body.len(),
            TAIKAI_ANCHOR_REQUEST_MAX_BYTES,
        )
        .map_err(|err| err.to_string())?;
        persist_anchor_request_capture(spool_dir, base_id.as_str(), &body).map_err(|err| {
            format!(
                "failed to persist Taikai anchor request payload `{}`: {err}",
                spool_dir
                    .join(format!(
                        "{TAIKAI_ANCHOR_REQUEST_PREFIX}{base_id}{TAIKAI_ANCHOR_REQUEST_SUFFIX}"
                    ))
                    .display()
            )
        })?;
        let sentinel_path = spool_dir.join(format!(
            "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{base_id}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}"
        ));
        Ok(PendingUpload {
            base_id,
            body,
            sentinel_path,
            checkpoint,
        })
    }
    fn validate_anchor_receipt(
        encoded: &[u8],
        expected_base_id: &str,
        request_body: &[u8],
        receipt_public_key: &iroha_crypto::PublicKey,
    ) -> Result<TaikaiAnchorReceiptV1, String> {
        if encoded.is_empty() || encoded.len() > TAIKAI_ANCHOR_RESPONSE_MAX_BYTES {
            return Err(format!(
                "Taikai anchor receipt must contain 1..={TAIKAI_ANCHOR_RESPONSE_MAX_BYTES} bytes"
            ));
        }
        let receipt: TaikaiAnchorReceiptV1 = json::from_slice(encoded)
            .map_err(|err| format!("failed to decode Taikai anchor receipt JSON: {err}"))?;
        if receipt.body.base_id != expected_base_id {
            return Err(format!(
                "Taikai anchor receipt base_id `{}` does not match `{expected_base_id}`",
                receipt.body.base_id
            ));
        }
        if !valid_spool_artifact_base_id(&receipt.body.base_id) {
            return Err("Taikai anchor receipt base_id is not canonical".to_owned());
        }
        let expected_digest = *blake3_hash(request_body).as_bytes();
        if receipt.body.request_digest != expected_digest {
            return Err(
                "Taikai anchor receipt request digest does not match the upload".to_owned(),
            );
        }
        receipt
            .verify(receipt_public_key)
            .map_err(|err| format!("Taikai anchor receipt signature validation failed: {err}"))?;
        Ok(receipt)
    }
    fn read_verified_anchor_ack(
        spool_dir: &Path,
        sentinel_path: &Path,
        expected_base_id: &str,
        receipt_public_key: &iroha_crypto::PublicKey,
    ) -> Result<AnchorAckRecord, String> {
        let marker = read_anchor_file(
            sentinel_path,
            "Taikai anchor sentinel",
            TAIKAI_ANCHOR_SENTINEL_MAX_BYTES,
        )
        .map_err(|err| {
            format!(
                "failed to validate Taikai anchor sentinel `{}`: {err}",
                sentinel_path.display()
            )
        })?;
        let request_path = spool_dir.join(format!(
            "{TAIKAI_ANCHOR_REQUEST_PREFIX}{expected_base_id}{TAIKAI_ANCHOR_REQUEST_SUFFIX}"
        ));
        let request_body = read_anchor_file(
            &request_path,
            "Taikai anchor request capture",
            TAIKAI_ANCHOR_REQUEST_MAX_BYTES,
        )?;
        validate_anchor_receipt(&marker, expected_base_id, &request_body, receipt_public_key)
            .map(|receipt| AnchorAckRecord::verified(receipt, &marker))
            .map_err(|err| {
                format!(
                    "Taikai anchor sentinel `{}` is not a verified receipt: {err}",
                    sentinel_path.display()
                )
            })
    }
    fn prune_anchor_ack_history(
        spool_dir: &Path,
        receipt_public_key: &iroha_crypto::PublicKey,
        history: &mut AnchorHistory,
    ) -> Result<(), String> {
        let Some(dir) = open_taikai_spool_dir(spool_dir)? else {
            return Ok(());
        };
        let mut evicted = Vec::new();
        // A damaged entry must remain visible, but cannot suspend retention
        // of every other verified acknowledgement in the spool.
        let mut first_error = None;
        for entry in dir {
            let entry = entry.map_err(|err| {
                format!(
                    "failed to scan Taikai anchor acknowledgements in `{}`: {err}",
                    spool_dir.display()
                )
            })?;
            let Some(record) = read_anchor_ack_record(spool_dir, &entry, receipt_public_key)
                .unwrap_or_else(|err| {
                    first_error.get_or_insert(err);
                    None
                })
            else {
                continue;
            };
            if let Err(err) =
                retire_anchored_source_artifacts(spool_dir, &record.base_id, receipt_public_key)
            {
                first_error.get_or_insert_with(|| {
                    format!(
                        "failed to retire acknowledged Taikai source artifacts for `{}`: {err}",
                        record.base_id
                    )
                });
                continue;
            }
            retain_anchor_ack(history, record, &mut evicted);
            if evicted.len() == TAIKAI_ANCHOR_BATCH_MAX
                && let Err(err) = prune_evicted_acks(spool_dir, std::mem::take(&mut evicted))
            {
                first_error.get_or_insert(err);
            }
        }
        prune_evicted_acks(spool_dir, evicted)?;
        first_error.map_or(Ok(()), Err)
    }
    /// Keep only the latest signed records. The caller flushes evictions in
    /// bounded groups without rescanning the directory for each page.
    fn retain_anchor_ack(
        history: &mut AnchorHistory,
        record: AnchorAckRecord,
        evicted: &mut Vec<AnchorAckRecord>,
    ) {
        history.push(Reverse(record));
        if history.len() > TAIKAI_ANCHOR_ACK_RETENTION_MAX
            && let Some(Reverse(oldest)) = history.pop()
        {
            evicted.push(oldest);
        }
    }

    fn prune_evicted_acks(spool: &Path, evicted: Vec<AnchorAckRecord>) -> Result<(), String> {
        // Each receipt was durable before its source was unlinked. Flush
        // those unlinks before touching evidence, including on partial page
        // failure and after an interruption between delivery and this barrier.
        sync_dir(spool).map_err(|err| format!("failed to sync retired Taikai uploads: {err}"))?;
        if evicted.is_empty() {
            return Ok(());
        }
        let mut first_error = None;
        for record in evicted {
            if let Err(err) = remove_anchor_ack_record(spool, &record) {
                first_error.get_or_insert(err);
            }
        }
        // Sync even if a capture unlink failed after its marker was removed.
        sync_dir(spool).map_err(|err| {
            format!(
                "failed to sync pruned Taikai anchor acknowledgements in {}: {err}",
                spool.display()
            )
        })?;
        first_error.map_or(Ok(()), Err)
    }
    fn read_anchor_ack_record(
        spool_dir: &Path,
        entry: &fs::DirEntry,
        receipt_public_key: &iroha_crypto::PublicKey,
    ) -> Result<Option<AnchorAckRecord>, String> {
        let file_name = entry.file_name();
        let Some(base_id) = taikai_anchor_sentinel_base_id(&file_name)?.map(ToOwned::to_owned)
        else {
            return Ok(None);
        };
        if !valid_spool_artifact_base_id(&base_id) {
            return Err(format!(
                "Taikai anchor sentinel has malformed spool artifact id `{base_id}`"
            ));
        }
        verified_or_quarantined_ack(spool_dir, &entry.path(), &base_id, receipt_public_key)
    }
    /// Recovery and retention both require the pinned signature over the
    /// original request. Invalid markers can never retire the source upload.
    fn verified_or_quarantined_ack(
        spool_dir: &Path,
        sentinel_path: &Path,
        base_id: &str,
        receipt_public_key: &iroha_crypto::PublicKey,
    ) -> Result<Option<AnchorAckRecord>, String> {
        let receipt = match read_verified_anchor_ack(
            spool_dir,
            sentinel_path,
            base_id,
            receipt_public_key,
        ) {
            Ok(receipt) => receipt,
            Err(reason) => {
                let marker = read_anchor_file(
                    sentinel_path,
                    "Taikai anchor sentinel",
                    TAIKAI_ANCHOR_SENTINEL_MAX_BYTES,
                )
                .map_err(|read_err| {
                    format!(
                        "{reason}; failed to read invalid Taikai anchor sentinel `{}` for quarantine: {read_err}",
                        sentinel_path.display()
                    )
                })?;
                let quarantine_path = quarantine_invalid_anchor_sentinel(sentinel_path, &marker)
                    .map_err(|quarantine_err| {
                        format!(
                            "{reason}; failed to quarantine invalid Taikai anchor sentinel `{}`: {quarantine_err}",
                            sentinel_path.display()
                        )
                    })?;
                iroha_logger::warn!(
                    base = base_id,
                    sentinel = %sentinel_path.display(),
                    quarantine = %quarantine_path.display(),
                    reason,
                    "quarantined invalid Taikai anchor acknowledgement"
                );
                return Ok(None);
            }
        };
        Ok(Some(receipt))
    }
    fn remove_anchor_ack_record(spool_dir: &Path, record: &AnchorAckRecord) -> Result<(), String> {
        let base_id = &record.base_id;
        let sentinel_path = spool_dir.join(format!(
            "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{base_id}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}"
        ));
        let request_path = spool_dir.join(format!(
            "{TAIKAI_ANCHOR_REQUEST_PREFIX}{base_id}{TAIKAI_ANCHOR_REQUEST_SUFFIX}"
        ));
        // The heap stores only records authenticated during this sweep. Match
        // the exact bytes again before pruning, including the marker itself.
        for (path, label, limit, expected) in [
            (
                &sentinel_path,
                "Taikai anchor sentinel",
                TAIKAI_ANCHOR_SENTINEL_MAX_BYTES,
                record.marker_digest,
            ),
            (
                &request_path,
                "Taikai anchor request capture",
                TAIKAI_ANCHOR_REQUEST_MAX_BYTES,
                record.request_digest,
            ),
        ] {
            let bytes = read_anchor_file(path, label, limit)?;
            if blake3_hash(&bytes).as_bytes() != &expected {
                return Err(format!("{label} changed before retirement for `{base_id}`"));
            }
        }
        for (name, label) in anchored_source_artifacts(base_id) {
            let path = spool_dir.join(name);
            match fs::symlink_metadata(&path) {
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(format!(
                        "failed to inspect acknowledged {label} `{}`: {err}",
                        path.display()
                    ));
                }
                Ok(_) => {
                    return Err(format!(
                        "refusing to prune Taikai anchor acknowledgement while {label} remains: {}",
                        path.display()
                    ));
                }
            }
        }
        // Remove the sentinel first so a crash cannot strand a receipt
        // without the request capture needed to verify it after restart.
        remove_regular_taikai_file_if_present(&sentinel_path, "Taikai anchor sentinel")
            .map_err(|err| err.to_string())?;
        remove_regular_taikai_file_if_present(&request_path, "Taikai anchor request capture")
            .map_err(|err| err.to_string())?;
        Ok(())
    }
    fn open_taikai_spool_dir(spool_dir: &Path) -> Result<Option<fs::ReadDir>, String> {
        let metadata = match fs::symlink_metadata(spool_dir) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(format!(
                    "failed to read Taikai spool directory `{}`: {err}",
                    spool_dir.display()
                ));
            }
        };
        validate_taikai_spool_dir_metadata(spool_dir, &metadata).map_err(|err| err.to_string())?;
        fs::read_dir(spool_dir).map(Some).map_err(|err| {
            format!(
                "failed to read Taikai spool directory `{}`: {err}",
                spool_dir.display()
            )
        })
    }
    async fn create_taikai_spool_dir_no_follow_async(spool_dir: &Path) -> Result<(), String> {
        async_fs::create_dir_all(spool_dir).await.map_err(|err| {
            format!(
                "failed to create Taikai spool directory `{}`: {err}",
                spool_dir.display()
            )
        })?;
        let metadata = async_fs::symlink_metadata(spool_dir).await.map_err(|err| {
            format!(
                "failed to inspect Taikai spool directory `{}`: {err}",
                spool_dir.display()
            )
        })?;
        validate_taikai_spool_dir_metadata(spool_dir, &metadata).map_err(|err| err.to_string())
    }
    fn read_anchor_file(path: &Path, label: &str, maximum: usize) -> Result<Vec<u8>, String> {
        read_optional_anchor_file(path, label, maximum)?.ok_or_else(|| {
            format!(
                "failed to read {label} `{}`: entity not found",
                path.display()
            )
        })
    }
    fn read_optional_anchor_file(
        path: &Path,
        label: &str,
        maximum: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        let result = read_regular_taikai_file_bounded(path, label, maximum);
        match result {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!(
                "failed to read {label} `{}`: {err}",
                path.display()
            )),
        }
    }
    fn valid_spool_artifact_base_id(base_id: &str) -> bool {
        is_canonical_taikai_anchor_base_id(base_id)
    }
    fn taikai_envelope_file_name(name: &OsStr) -> Result<Option<&str>, String> {
        if let Some(name) = name.to_str() {
            return Ok(
                (name.starts_with("taikai-envelope-") && name.ends_with(".norito")).then_some(name),
            );
        }
        if non_utf8_artifact_name_matches(name, b"taikai-envelope-", b".norito") {
            return Err("Taikai envelope filename is not valid UTF-8".to_string());
        }
        Ok(None)
    }
    fn taikai_anchor_sentinel_base_id(name: &OsStr) -> Result<Option<&str>, String> {
        let Some(name) = name.to_str() else {
            if non_utf8_artifact_name_matches(
                name,
                TAIKAI_ANCHOR_SENTINEL_PREFIX.as_bytes(),
                TAIKAI_ANCHOR_SENTINEL_SUFFIX.as_bytes(),
            ) {
                return Err("Taikai anchor sentinel filename is not valid UTF-8".to_string());
            }
            return Ok(None);
        };
        let Some(base_id) = name
            .strip_prefix(TAIKAI_ANCHOR_SENTINEL_PREFIX)
            .and_then(|name| name.strip_suffix(TAIKAI_ANCHOR_SENTINEL_SUFFIX))
        else {
            return Ok(None);
        };
        Ok(Some(base_id))
    }
    #[cfg(unix)]
    fn non_utf8_artifact_name_matches(name: &OsStr, prefix: &[u8], suffix: &[u8]) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let bytes = name.as_bytes();
        bytes.starts_with(prefix) && bytes.ends_with(suffix)
    }
    #[cfg(not(unix))]
    fn non_utf8_artifact_name_matches(_name: &OsStr, _prefix: &[u8], _suffix: &[u8]) -> bool {
        false
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[cfg(windows)]
        #[test]
        fn native_artifact_publication_syncs_parent_and_preserves_exact_retry() {
            let directory = tempfile::tempdir().expect("native Taikai artifact fixture");
            let target = directory.path().join("artifact.norito");
            let staged = directory.path().join("artifact.tmp");
            let bytes = b"exact Taikai artifact";
            write_temp_artifact(&staged, bytes).expect("write and flush native artifact");
            install_artifact_without_overwrite(&staged, &target, bytes, "native fixture")
                .expect("publish native artifact and synchronize parent");
            assert!(!staged.exists());
            assert_eq!(fs::read(&target).expect("published bytes"), bytes);
            write_temp_artifact(&staged, bytes).expect("stage exact retry");
            install_artifact_without_overwrite(&staged, &target, bytes, "native fixture")
                .expect("accept exact existing artifact");
            assert!(!staged.exists());
            assert_eq!(fs::read(&target).expect("retry bytes"), bytes);
            sync_dir(&target).expect_err("an artifact is not a directory");
            assert_eq!(fs::read(&target).expect("bytes after refusal"), bytes);
        }
        fn anchor_worker_config(poll_interval: Duration) -> DaTaikaiAnchor {
            DaTaikaiAnchor {
                endpoint: reqwest::Url::parse("https://anchor.example")
                    .expect("valid anchor endpoint"),
                api_token: None,
                receipt_public_key: test_anchor_receipt_public_key(),
                poll_interval,
                request_timeout: Duration::from_secs(1),
            }
        }
        fn anchor_test_base_id(sequence: usize) -> String {
            format!(
                "00000001-0000000000000002-{sequence:016x}-\
                 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-\
                 bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            )
        }
        #[test]
        fn invalid_anchor_quarantine_bounds_names_and_preserves_exact_evidence() {
            let directory = tempfile::tempdir().expect("quarantine fixture");
            let source = directory.path().join(format!(
                "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}",
                "a".repeat(220),
            ));
            fs::write(&source, b"invalid-first").unwrap();
            let first = quarantine_invalid_anchor_sentinel(&source, b"invalid-first").unwrap();
            assert!(first.file_name().unwrap().len() < 255);
            assert_eq!(fs::read(&first).unwrap(), b"invalid-first");
            assert!(!source.exists());
            fs::write(&source, b"invalid-first").unwrap();
            assert_eq!(
                quarantine_invalid_anchor_sentinel(&source, b"invalid-first").unwrap(),
                first
            );
            fs::write(&source, b"invalid-second").unwrap();
            let second = quarantine_invalid_anchor_sentinel(&source, b"invalid-second").unwrap();
            assert_ne!(first, second);
            assert_eq!(fs::read(&first).unwrap(), b"invalid-first");
            assert_eq!(fs::read(&second).unwrap(), b"invalid-second");
            let other = directory.path().join("taikai-anchor-other.ok");
            fs::write(&other, b"invalid-first").unwrap();
            assert_ne!(
                quarantine_invalid_anchor_sentinel(&other, b"invalid-first").unwrap(),
                first
            );
            fs::write(&first, b"conflicting evidence").unwrap();
            fs::write(&source, b"invalid-first").unwrap();
            quarantine_invalid_anchor_sentinel(&source, b"invalid-first")
                .expect_err("conflicting evidence must not be overwritten or retire the source");
            assert_eq!(fs::read(&source).unwrap(), b"invalid-first");
            assert_eq!(fs::read(&first).unwrap(), b"conflicting evidence");
        }
        #[tokio::test]
        async fn anchor_worker_startup_is_fallible_and_shutdown_owned() {
            let directory = tempfile::tempdir().expect("tempdir");
            let shutdown = ShutdownSignal::new();
            let zero_interval = spawn_anchor_worker(
                directory.path().to_path_buf(),
                anchor_worker_config(Duration::ZERO),
                shutdown.clone(),
            )
            .await
            .expect_err("zero interval must fail startup");
            assert!(zero_interval.contains("greater than zero"));

            fs::write(
                directory.path().join(TAIKAI_SPOOL_SUBDIR),
                b"not a directory",
            )
            .expect("block spool directory");
            let invalid_store = spawn_anchor_worker(
                directory.path().to_path_buf(),
                anchor_worker_config(Duration::from_secs(1)),
                shutdown,
            )
            .await
            .expect_err("unsafe spool path must fail startup");
            assert!(invalid_store.contains("Taikai spool directory"));

            let directory = tempfile::tempdir().expect("valid worker tempdir");
            let shutdown = ShutdownSignal::new();
            let worker = spawn_anchor_worker(
                directory.path().to_path_buf(),
                anchor_worker_config(Duration::from_secs(1)),
                shutdown.clone(),
            )
            .await
            .expect("valid worker starts");
            shutdown.send();
            assert_eq!(
                worker.await.expect("worker joins"),
                crate::ToriiCriticalWorkerExit::StoppedByShutdown
            );
        }
        #[test]
        fn taikai_artifact_size_accepts_boundary_and_rejects_overflow() {
            ensure_taikai_artifact_size("test artifact", 8, 8).expect("exact boundary accepts");
            let err = ensure_taikai_artifact_size("test artifact", 9, 8)
                .expect_err("one byte over the limit rejects");
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("exceeding the 8-byte limit"));
        }
        #[test]
        fn oversized_envelope_is_rejected_before_spool_creation() {
            let dir = tempfile::tempdir().expect("tempdir");
            let storage_ticket = StorageTicketId::new([0xAA; 32]);
            let fingerprint = ReplayFingerprint::from_hash(blake3_hash(b"oversized-envelope"));
            let oversized = vec![0_u8; TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES + 1];
            let err = persist_envelope(
                dir.path(),
                LaneId::new(1),
                2,
                3,
                &storage_ticket,
                &fingerprint,
                &oversized,
            )
            .expect_err("oversized envelope must fail closed");
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("exceeding"));
            assert!(
                !dir.path().join(TAIKAI_SPOOL_SUBDIR).exists(),
                "oversized append must not create the spool directory"
            );
        }
        #[test]
        fn unverified_anchor_sentinel_does_not_suppress_replayed_artifact() {
            let dir = tempfile::tempdir().expect("tempdir");
            let storage_ticket = StorageTicketId::new([0xAA; 32]);
            let fingerprint = ReplayFingerprint::from_hash(blake3_hash(b"replayed-envelope"));
            let base_id =
                taikai_artifact_base_id(LaneId::new(1), 2, 3, &storage_ticket, &fingerprint);
            let spool_dir = dir.path().join(TAIKAI_SPOOL_SUBDIR);
            fs::create_dir(&spool_dir).expect("create spool directory");
            fs::write(
                spool_dir.join(format!(
                    "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{base_id}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}"
                )),
                b"unverified receipt",
            )
            .expect("write unverified receipt");

            let persisted = persist_envelope(
                dir.path(),
                LaneId::new(1),
                2,
                3,
                &storage_ticket,
                &fingerprint,
                b"envelope",
            )
            .expect("replay must remain materialized for receipt verification");

            assert!(persisted.is_some());
            assert_eq!(
                fs::read(spool_dir.join(format!("taikai-envelope-{base_id}.norito")))
                    .expect("read replayed envelope"),
                b"envelope"
            );
        }
        #[tokio::test]
        async fn pending_envelope_selection_is_sorted_and_batch_bounded() {
            let dir = tempfile::tempdir().expect("tempdir");
            let spool_dir = dir.path().join(TAIKAI_SPOOL_SUBDIR);
            async_fs::create_dir(&spool_dir)
                .await
                .expect("create spool");
            let total = TAIKAI_ANCHOR_BATCH_MAX + 2;
            for sequence in (0..total).rev() {
                let base_id = anchor_test_base_id(sequence);
                async_fs::write(
                    spool_dir.join(format!("taikai-envelope-{base_id}.norito")),
                    b"envelope",
                )
                .await
                .expect("write envelope");
                async_fs::write(
                    spool_dir.join(format!(
                        "{TAIKAI_ANCHOR_READY_PREFIX}{base_id}{TAIKAI_ANCHOR_READY_SUFFIX}"
                    )),
                    TAIKAI_ANCHOR_FRAGMENT_MARKER,
                )
                .await
                .expect("write readiness marker");
            }
            let mut sweep = AnchorSweep::default();
            let pending = collect_pending_envelopes(
                &spool_dir,
                &test_anchor_receipt_public_key(),
                &mut sweep,
                TAIKAI_ANCHOR_BATCH_MAX,
            )
            .expect("select bounded batch");
            let observed: Vec<_> = pending
                .into_iter()
                .map(|candidate| candidate.base_id)
                .collect();
            let expected: Vec<_> = (0..TAIKAI_ANCHOR_BATCH_MAX)
                .map(anchor_test_base_id)
                .collect();
            assert_eq!(observed, expected);
            // An arrival beyond the initial high-water mark waits for the
            // next sweep even if the first page could not be delivered.
            let later = anchor_test_base_id(total);
            async_fs::write(
                spool_dir.join(format!("taikai-envelope-{later}.norito")),
                b"envelope",
            )
            .await
            .expect("write new envelope");
            async_fs::write(
                spool_dir.join(format!(
                    "{TAIKAI_ANCHOR_READY_PREFIX}{later}{TAIKAI_ANCHOR_READY_SUFFIX}"
                )),
                TAIKAI_ANCHOR_FRAGMENT_MARKER,
            )
            .await
            .expect("write readiness marker");
            let remaining = collect_pending_envelopes(
                &spool_dir,
                &test_anchor_receipt_public_key(),
                &mut sweep,
                TAIKAI_ANCHOR_BATCH_MAX,
            )
            .expect("select final page");
            assert_eq!(
                remaining
                    .into_iter()
                    .map(|candidate| candidate.base_id)
                    .collect::<Vec<_>>(),
                (TAIKAI_ANCHOR_BATCH_MAX..total)
                    .map(anchor_test_base_id)
                    .collect::<Vec<_>>()
            );
            assert!(sweep.after.is_none());
        }
        #[tokio::test]
        async fn bounded_anchor_artifact_read_rejects_oversized_sparse_file() {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("taikai-envelope.norito");
            let file = async_fs::File::create(&path)
                .await
                .expect("create artifact");
            file.set_len(65).await.expect("extend sparse artifact");
            let err = read_anchor_file(&path, "Taikai envelope", 64)
                .expect_err("oversized artifact rejects before buffering");
            assert!(err.contains("exceeding the 64-byte limit"));
        }
        #[test]
        fn anchored_source_retirement_preserves_bounded_audit_artifacts() {
            let dir = tempfile::tempdir().expect("tempdir");
            let spool_dir = dir.path();
            let base_id = anchor_test_base_id(7);
            let source_names = [
                format!("taikai-envelope-{base_id}.norito"),
                format!("taikai-indexes-{base_id}.json"),
                format!("taikai-ssm-{base_id}.norito"),
                format!("{TAIKAI_ANCHOR_READY_PREFIX}{base_id}{TAIKAI_ANCHOR_READY_SUFFIX}"),
            ];
            for name in &source_names {
                fs::write(spool_dir.join(name), b"artifact").expect("write source artifact");
            }
            let sentinel = spool_dir.join(format!(
                "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{base_id}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}"
            ));
            let capture = spool_dir.join(format!(
                "{TAIKAI_ANCHOR_REQUEST_PREFIX}{base_id}{TAIKAI_ANCHOR_REQUEST_SUFFIX}"
            ));
            fs::write(
                &sentinel,
                test_anchor_receipt_bytes(&base_id, b"request", 1),
            )
            .expect("write sentinel");
            fs::write(&capture, b"request").expect("write capture");
            retire_anchored_source_artifacts(
                spool_dir,
                &base_id,
                &test_anchor_receipt_public_key(),
            )
            .expect("retire source artifacts");
            for name in source_names {
                assert!(!spool_dir.join(name).exists(), "source artifact remains");
            }
            assert!(sentinel.exists(), "durable acknowledgement must remain");
            assert!(capture.exists(), "bounded request capture must remain");
        }
        #[test]
        fn anchor_ack_pruning_rechecks_verified_files_and_retired_source() {
            let dir = tempfile::tempdir().unwrap();
            let spool = dir.path();
            let base_id = anchor_test_base_id(7);
            let marker = spool.join(format!(
                "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{base_id}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}"
            ));
            let capture = spool.join(format!(
                "{TAIKAI_ANCHOR_REQUEST_PREFIX}{base_id}{TAIKAI_ANCHOR_REQUEST_SUFFIX}"
            ));
            let ack = test_anchor_receipt_bytes(&base_id, b"request", 1);
            fs::write(&marker, &ack).unwrap();
            fs::write(&capture, b"request").unwrap();
            let record = read_verified_anchor_ack(
                spool,
                &marker,
                &base_id,
                &test_anchor_receipt_public_key(),
            )
            .unwrap();

            // A replacement may itself be valid, but it was never selected
            // for eviction by the authenticated retention heap.
            fs::write(&marker, test_anchor_receipt_bytes(&base_id, b"request", 2)).unwrap();
            assert!(
                remove_anchor_ack_record(spool, &record)
                    .unwrap_err()
                    .contains("sentinel changed")
            );
            fs::write(&marker, &ack).unwrap();
            fs::write(&capture, b"changed").unwrap();
            assert!(
                remove_anchor_ack_record(spool, &record)
                    .unwrap_err()
                    .contains("capture changed")
            );
            fs::write(&capture, b"request").unwrap();
            for (name, label) in anchored_source_artifacts(&base_id) {
                let source = spool.join(name);
                fs::write(&source, b"retry").unwrap();
                let error = prune_evicted_acks(spool, vec![record.clone()]).unwrap_err();
                assert!(error.contains(&format!("{label} remains")), "{error}");
                fs::remove_file(source).unwrap();
            }
            assert_eq!(fs::read(&marker).unwrap(), ack);
            assert_eq!(fs::read(&capture).unwrap(), b"request");
        }
        #[tokio::test]
        async fn anchor_ack_history_retains_only_deterministic_newest_window() {
            let dir = tempfile::tempdir().expect("tempdir");
            let spool_dir = dir.path().join(TAIKAI_SPOOL_SUBDIR);
            async_fs::create_dir(&spool_dir)
                .await
                .expect("create spool");
            let total = TAIKAI_ANCHOR_ACK_RETENTION_MAX + 2;
            for sequence in 0..total {
                let base_id = anchor_test_base_id(sequence);
                let request_body = b"request";
                async_fs::write(
                    spool_dir.join(format!(
                        "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{base_id}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}"
                    )),
                    test_anchor_receipt_bytes(
                        &base_id,
                        request_body,
                        u64::try_from(sequence).expect("small sequence") + 1,
                    ),
                )
                .await
                .expect("write sentinel");
                async_fs::write(
                    spool_dir.join(format!(
                        "{TAIKAI_ANCHOR_REQUEST_PREFIX}{base_id}{TAIKAI_ANCHOR_REQUEST_SUFFIX}"
                    )),
                    request_body,
                )
                .await
                .expect("write request capture");
            }
            // Model restart after a durable receipt but before the last
            // source companions were removed. A blocked unlink must protect
            // the evidence even for the oldest acknowledged request.
            let oldest = anchor_test_base_id(0);
            let source = spool_dir.join(format!("taikai-envelope-{oldest}.norito"));
            let obstacle = spool_dir.join(format!("taikai-ssm-{oldest}.norito"));
            fs::write(&source, b"partially retired").unwrap();
            fs::create_dir(&obstacle).unwrap();
            let err = prune_anchor_ack_history(
                &spool_dir,
                &test_anchor_receipt_public_key(),
                &mut AnchorHistory::new(),
            )
            .expect_err("failed retirement must preserve the receipt for recovery");
            assert!(err.contains(&oldest), "{err}");
            assert!(source.is_file());
            assert!(
                spool_dir
                    .join(format!(
                        "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{oldest}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}"
                    ))
                    .is_file()
            );
            assert!(
                spool_dir
                    .join(format!(
                        "{TAIKAI_ANCHOR_REQUEST_PREFIX}{oldest}{TAIKAI_ANCHOR_REQUEST_SUFFIX}"
                    ))
                    .is_file()
            );
            fs::remove_dir(&obstacle).unwrap();

            let blocked = spool_dir.join(format!(
                "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}",
                anchor_test_base_id(total)
            ));
            async_fs::create_dir(&blocked).await.unwrap();
            let err = prune_anchor_ack_history(
                &spool_dir,
                &test_anchor_receipt_public_key(),
                &mut AnchorHistory::new(),
            )
            .expect_err("blocked sentinel must be reported without suspending retention");
            assert!(err.contains(&anchor_test_base_id(total)));
            assert!(blocked.is_dir());
            assert!(!source.exists());
            for sequence in 0..total {
                let base_id = anchor_test_base_id(sequence);
                let sentinel = spool_dir.join(format!(
                    "{TAIKAI_ANCHOR_SENTINEL_PREFIX}{base_id}{TAIKAI_ANCHOR_SENTINEL_SUFFIX}"
                ));
                let capture = spool_dir.join(format!(
                    "{TAIKAI_ANCHOR_REQUEST_PREFIX}{base_id}{TAIKAI_ANCHOR_REQUEST_SUFFIX}"
                ));
                let should_remain = sequence >= total - TAIKAI_ANCHOR_ACK_RETENTION_MAX;
                assert_eq!(sentinel.exists(), should_remain, "sentinel retention");
                assert_eq!(capture.exists(), should_remain, "capture retention");
            }
        }
        #[test]
        fn encode_base32_lower_uses_lowercase_no_padding_alphabet() {
            assert_eq!(encode_base32_lower(b""), "");
            assert_eq!(encode_base32_lower(b"foo"), "mzxw6");
            assert_eq!(encode_base32_lower(&[0xff, 0x00]), "74aa");
        }
        #[cfg(unix)]
        #[test]
        fn taikai_envelope_file_name_rejects_non_utf8_shaped_name() {
            use std::{ffi::OsString, os::unix::ffi::OsStringExt};
            let name = OsString::from_vec(b"taikai-envelope-\xFF.norito".to_vec());
            let err = taikai_envelope_file_name(name.as_os_str())
                .expect_err("non-UTF8 envelope-shaped name rejects");
            assert!(err.contains("not valid UTF-8"));
        }
        #[cfg(unix)]
        #[test]
        fn taikai_envelope_file_name_ignores_unrelated_non_utf8_name() {
            use std::{ffi::OsString, os::unix::ffi::OsStringExt};
            let name = OsString::from_vec(b"taikai-index-\xFF.norito".to_vec());
            assert!(
                taikai_envelope_file_name(name.as_os_str())
                    .expect("unrelated non-UTF8 name is ignored")
                    .is_none()
            );
        }
        #[tokio::test]
        async fn taikai_anchor_reader_rejects_oversized_artifact() {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("taikai-artifact.norito");
            async_fs::write(&path, b"replacement-artifact")
                .await
                .expect("seed oversized artifact");
            let err =
                read_optional_anchor_file(&path, "Taikai artifact test", b"old-artifact".len())
                    .expect_err("oversized artifact must reject");
            assert!(err.contains("exceeding"), "unexpected error: {err}");
        }
        #[cfg(unix)]
        #[tokio::test]
        async fn taikai_anchor_read_revalidation_rejects_symlink_replacement() {
            use std::os::unix::fs::symlink;
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("taikai-artifact.norito");
            async_fs::write(&path, b"old-artifact")
                .await
                .expect("seed artifact");
            let target = dir.path().join("artifact-target.norito");
            async_fs::write(&target, b"old-artifact")
                .await
                .expect("write symlink target");
            async_fs::remove_file(&path)
                .await
                .expect("remove original artifact");
            symlink(&target, &path).expect("replace artifact with symlink");
            let err =
                read_optional_anchor_file(&path, "Taikai artifact test", b"old-artifact".len())
                    .expect_err("symlink replacement must reject");
            assert!(
                err.contains("Taikai artifact test") && err.contains("taikai-artifact.norito"),
                "unexpected error: {err}"
            );
            assert!(
                fs::symlink_metadata(&path)
                    .expect("inspect symlink")
                    .file_type()
                    .is_symlink(),
                "failed revalidation should leave symlink visible"
            );
            assert!(target.exists(), "symlink target should not be removed");
        }
    }
}
#[cfg(test)]
use iroha_data_model::taikai::TAIKAI_ANCHOR_RECEIPT_SCHEMA_V1;
#[cfg(test)]
use iroha_data_model::taikai::TAIKAI_ANCHOR_RECEIPT_VERSION_V1;
#[cfg(test)]
use iroha_data_model::taikai::TaikaiAnchorReceiptBodyV1;
pub use taikai_ingest::spawn_anchor_worker;
/// Extract the Taikai stream label from metadata for telemetry tagging.
pub(crate) fn stream_label_from_metadata(metadata: &ExtraMetadata) -> Option<String> {
    metadata
        .items
        .iter()
        .find(|entry| entry.key == META_TAIKAI_STREAM_ID)
        .and_then(|entry| std::str::from_utf8(&entry.value).ok())
        .map(|value| value.trim().to_owned())
}
/// Validate the proof tier metadata against the enforced storage class.
pub(crate) fn validate_da_proof_tier(
    metadata: &ExtraMetadata,
    expected_storage_class: StorageClass,
) -> Result<(), (StatusCode, String)> {
    let entry = metadata
        .items
        .iter()
        .find(|entry| entry.key == META_DA_PROOF_TIER)
        .ok_or_else(|| {
            taikai_ingest::bad_request(
                META_DA_PROOF_TIER,
                "metadata entry is required for Taikai segments",
            )
        })?;
    if entry.visibility != MetadataVisibility::Public
        || !matches!(entry.encryption, MetadataEncryption::None)
    {
        return Err(taikai_ingest::bad_request(
            META_DA_PROOF_TIER,
            "metadata entry must be public and unencrypted",
        ));
    }
    let value = std::str::from_utf8(&entry.value)
        .map_err(|_| taikai_ingest::bad_request(META_DA_PROOF_TIER, "value must be UTF-8"))?
        .trim();
    let expected = storage_class_label(expected_storage_class);
    if value != expected {
        return Err(taikai_ingest::bad_request(
            META_DA_PROOF_TIER,
            format!("tier `{value}` does not match enforced storage class `{expected}`"),
        ));
    }
    Ok(())
}
#[derive(Debug)]
/// Result details from validating a Taikai signing manifest.
pub(crate) struct TaikaiSsmOutcome {
    /// Canonical publisher authenticated by the SSM signature.
    pub(crate) publisher_account: AccountId,
    /// Namespaced alias label referenced by the SSM.
    pub(crate) alias_label: String,
    /// Digest of the signing manifest payload.
    pub(crate) ssm_digest: BlobDigest,
    /// Stream-local routing identity derived from the signed transaction reference.
    pub(crate) alias_binding: TaikaiAliasBinding,
}
/// Validate a Taikai signing manifest payload against ingest artifacts.
pub(crate) fn validate_taikai_ssm(
    ssm_bytes: &[u8],
    (manifest_hash, car_digest): (&BlobDigest, &BlobDigest),
    envelope_bytes: &[u8],
    expected_sequence: u64,
) -> Result<TaikaiSsmOutcome, (StatusCode, String)> {
    taikai_ingest::ensure_taikai_artifact_size(
        "Taikai signing manifest",
        ssm_bytes.len(),
        TAIKAI_ANCHOR_SSM_MAX_BYTES,
    )
    .map_err(|err| taikai_ingest::bad_request(META_TAIKAI_SSM, err.to_string()))?;
    let signing_manifest: TaikaiSegmentSigningManifestV1 =
        decode_from_bytes(ssm_bytes).map_err(|err| {
            taikai_ingest::bad_request(
                META_TAIKAI_SSM,
                format!("failed to decode signing manifest: {err}"),
            )
        })?;
    if signing_manifest.body.version != TaikaiSegmentSigningBodyV1::VERSION {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_SSM,
            format!(
                "unsupported signing manifest version {}; expected {}",
                signing_manifest.body.version,
                TaikaiSegmentSigningBodyV1::VERSION
            ),
        ));
    }
    if signing_manifest.body.signed_unix_ms == 0 {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_SSM,
            "signed_unix_ms must be a non-zero production timestamp",
        ));
    }
    match signing_manifest.body.publisher_key.try_algorithm() {
        Ok(iroha_crypto::Algorithm::Ed25519) => {
            iroha_crypto::ed25519_parse_signature(signing_manifest.signature.payload()).map_err(
                |err| {
                    taikai_ingest::bad_request(
                        META_TAIKAI_SSM,
                        format!("publisher signature material malformed: {err}"),
                    )
                },
            )?;
        }
        Ok(suite @ (iroha_crypto::Algorithm::MlDsa | iroha_crypto::Algorithm::MlDsa87)) => {
            iroha_crypto::mldsa_parse_signature(suite, signing_manifest.signature.payload())
                .map_err(|err| {
                    taikai_ingest::bad_request(
                        META_TAIKAI_SSM,
                        format!("publisher signature material malformed: {err}"),
                    )
                })?;
        }
        _ => {}
    }
    signing_manifest
        .signature
        .verify(&signing_manifest.body.publisher_key, &signing_manifest.body)
        .map_err(|err| {
            taikai_ingest::bad_request(
                META_TAIKAI_SSM,
                format!("publisher signature verification failed: {err}"),
            )
        })?;
    if signing_manifest.body.publisher_account
        != AccountId::new(signing_manifest.body.publisher_key.clone())
    {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_SSM,
            "publisher account does not match the account controlled by publisher_key",
        ));
    }
    if &signing_manifest.body.manifest_hash != manifest_hash {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_SSM,
            "manifest hash mismatch between SSM and ingest artefact",
        ));
    }
    if &signing_manifest.body.car_digest != car_digest {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_SSM,
            "CAR digest mismatch between SSM and ingest artefact",
        ));
    }
    let envelope_hash = BlobDigest::from_hash(blake3_hash(envelope_bytes));
    if signing_manifest.body.segment_envelope_hash != envelope_hash {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_SSM,
            "envelope hash mismatch between SSM and ingest artefact",
        ));
    }
    if signing_manifest.body.segment_sequence != expected_sequence {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_SSM,
            "segment sequence mismatch between SSM and ingest metadata",
        ));
    }
    let alias_binding = signing_manifest.body.stream.alias_binding();
    let alias_label = format!("{}/{}", alias_binding.namespace, alias_binding.name);
    let ssm_digest = BlobDigest::from_hash(blake3_hash(ssm_bytes));
    Ok(TaikaiSsmOutcome {
        publisher_account: signing_manifest.body.publisher_account.clone(),
        alias_label,
        ssm_digest,
        alias_binding,
    })
}
/// Require the outer DA principal to be the publisher authenticated by the SSM.
pub(crate) fn validate_taikai_publisher_owner(
    outcome: &TaikaiSsmOutcome,
    authenticated_owner: &AccountId,
) -> Result<(), (StatusCode, String)> {
    if &outcome.publisher_account != authenticated_owner {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_SSM,
            "authenticated DA owner does not match the SSM publisher account",
        ));
    }
    Ok(())
}
/// Derive the Taikai availability class from the routing manifest metadata.
pub(crate) fn taikai_availability_from_metadata(
    metadata: &ExtraMetadata,
    trm_payload: Option<&[u8]>,
) -> Result<Option<TaikaiAvailabilityClass>, (StatusCode, String)> {
    let Some(bytes) = trm_payload else {
        return Ok(None);
    };
    taikai_ingest::ensure_taikai_artifact_size(
        "Taikai routing manifest",
        bytes.len(),
        TAIKAI_ANCHOR_TRM_MAX_BYTES,
    )
    .map_err(|err| taikai_ingest::bad_request(META_TAIKAI_TRM, err.to_string()))?;
    let manifest: TaikaiRoutingManifestV1 = decode_from_bytes(bytes).map_err(|err| {
        taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            format!("failed to decode routing manifest: {err}"),
        )
    })?;
    let event_id = taikai_ingest::parse_name(metadata, META_TAIKAI_EVENT_ID)?;
    let stream_id = taikai_ingest::parse_name(metadata, META_TAIKAI_STREAM_ID)?;
    let rendition_name = taikai_ingest::parse_name(metadata, META_TAIKAI_RENDITION_ID)?;
    let sequence = taikai_ingest::parse_u64_metadata(metadata, META_TAIKAI_SEGMENT_SEQUENCE)?;
    let route = validate_taikai_trm_binding(
        &manifest,
        event_id.as_ref(),
        stream_id.as_ref(),
        rendition_name.as_ref(),
        sequence,
    )?;
    Ok(Some(route.availability_class))
}

fn validate_taikai_trm_binding<'a>(
    manifest: &'a TaikaiRoutingManifestV1,
    expected_event: &str,
    expected_stream: &str,
    expected_rendition: &str,
    expected_sequence: u64,
) -> Result<&'a TaikaiRenditionRouteV1, (StatusCode, String)> {
    if manifest.version != TaikaiRoutingManifestV1::VERSION {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            format!(
                "unsupported manifest version {}; expected {}",
                manifest.version,
                TaikaiRoutingManifestV1::VERSION
            ),
        ));
    }
    if let Err(err) = manifest.validate() {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            format!("invalid routing manifest: {err}"),
        ));
    }
    if manifest.event_id.as_name().as_ref() != expected_event {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            format!(
                "manifest event_id `{}` does not match segment metadata `{expected_event}`",
                manifest.event_id.as_name()
            ),
        ));
    }
    if manifest.stream_id.as_name().as_ref() != expected_stream {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            format!(
                "manifest stream_id `{}` does not match segment metadata `{expected_stream}`",
                manifest.stream_id.as_name()
            ),
        ));
    }
    let Some(route) = manifest
        .renditions
        .iter()
        .find(|route| route.rendition_id.as_name().as_ref() == expected_rendition)
    else {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            format!("manifest missing rendition `{expected_rendition}` required by this segment"),
        ));
    };
    if !manifest.covers_sequence(expected_sequence) {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            "manifest window does not cover this segment sequence",
        ));
    }
    if !route.covers_sequence(expected_sequence) {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            format!(
                "rendition `{expected_rendition}` signing window does not cover this segment sequence"
            ),
        ));
    }
    Ok(route)
}
/// Validate a Taikai routing manifest payload against the segment envelope.
pub(crate) fn validate_taikai_trm(
    trm_bytes: &[u8],
    envelope: &taikai_ingest::EnvelopeArtifacts,
    ssm_alias_binding: &TaikaiAliasBinding,
) -> Result<TaikaiRoutingManifestV1, (StatusCode, String)> {
    taikai_ingest::ensure_taikai_artifact_size(
        "Taikai routing manifest",
        trm_bytes.len(),
        TAIKAI_ANCHOR_TRM_MAX_BYTES,
    )
    .map_err(|err| taikai_ingest::bad_request(META_TAIKAI_TRM, err.to_string()))?;
    let manifest: TaikaiRoutingManifestV1 = decode_from_bytes(trm_bytes).map_err(|err| {
        taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            format!("failed to decode routing manifest: {err}"),
        )
    })?;
    let route = validate_taikai_trm_binding(
        &manifest,
        envelope.telemetry.event_id.as_str(),
        envelope.telemetry.stream_id.as_str(),
        envelope.telemetry.rendition_id.as_str(),
        envelope.telemetry.segment_sequence,
    )?;
    if envelope.telemetry.segment_sequence != route.ssm_range.end_sequence
        || envelope.telemetry.segment_sequence != manifest.segment_window.end_sequence
    {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            "routing head must be the final sequence of its rendition and segment window",
        ));
    }
    if &manifest.alias_binding != ssm_alias_binding {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            "routing manifest alias binding must match the authenticated SSM alias binding",
        ));
    }
    if route.latest_manifest_hash != envelope.ingest.manifest_hash {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            "rendition latest_manifest_hash does not reference this segment manifest",
        ));
    }
    if route.latest_car != envelope.ingest.car {
        return Err(taikai_ingest::bad_request(
            META_TAIKAI_TRM,
            "rendition latest_car does not reference this segment CAR",
        ));
    }
    Ok(manifest)
}
/// Record Taikai ingest latency/drift metrics for telemetry.
pub(crate) fn record_taikai_ingest_metrics(
    telemetry: &MaybeTelemetry,
    cluster_label: &str,
    sample: &taikai_ingest::TaikaiTelemetrySample,
) {
    if !telemetry.is_enabled() {
        return;
    }
    telemetry.with_metrics(|handle| {
        if let Some(latency) = sample.ingest_latency_ms {
            handle.observe_taikai_ingest_latency(cluster_label, sample.stream_id.as_str(), latency);
        }
        if let Some(drift) = sample.live_edge_drift_ms {
            handle.observe_taikai_live_edge_drift(cluster_label, sample.stream_id.as_str(), drift);
        }
    });
}
/// Record a Taikai alias rotation event in telemetry.
pub(crate) fn record_taikai_alias_rotation_event(
    telemetry: &MaybeTelemetry,
    cluster_label: &str,
    manifest: &TaikaiRoutingManifestV1,
    manifest_digest_hex: &str,
) {
    if !telemetry.is_enabled() {
        return;
    }
    let event_label = manifest.event_id.as_name().as_ref().to_owned();
    let stream_label = manifest.stream_id.as_name().as_ref().to_owned();
    let alias_namespace = manifest.alias_binding.namespace.clone();
    let alias_name = manifest.alias_binding.name.clone();
    let window = manifest.segment_window;
    telemetry.with_metrics(|handle| {
        handle.record_taikai_alias_rotation(
            cluster_label,
            &event_label,
            &stream_label,
            &alias_namespace,
            &alias_name,
            window.start_sequence,
            window.end_sequence,
            manifest_digest_hex,
        );
    });
}
/// Record a Taikai ingest error classified by status code.
pub(crate) fn record_taikai_ingest_error(
    telemetry: &MaybeTelemetry,
    cluster_label: &str,
    stream_label: &str,
    status: StatusCode,
) {
    if !telemetry.is_enabled() {
        return;
    }
    let reason = status
        .canonical_reason()
        .map_or_else(|| Cow::Owned(status.as_u16().to_string()), Cow::Borrowed);
    telemetry.with_metrics(|handle| {
        handle.inc_taikai_ingest_error(cluster_label, stream_label, &reason);
    });
}
