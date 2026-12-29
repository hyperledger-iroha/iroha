//! Background, non-consensus ZK prover worker tied to attachments.
//!
//! - Periodically scans `zk_attachments` for new items and produces a report
//!   under `zk_prover/reports/<id>.json` with
//!   `{ id, ok, error, content_type, size, created_ms, processed_ms, latency_ms }`.
//!   Bounded query metadata is persisted independently under
//!   `zk_prover/report_index/<id>.json`, so saving one report never rewrites
//!   metadata for every other report.
//! - This module is strictly app-facing and non-forking. It must not affect consensus.
//! - Enabled and paced via `iroha_config` (torii.zk_prover_enabled, torii.zk_prover_scan_period_secs).
//!
//! The worker verifies `ProofAttachment` payloads (single or list, Norito or JSON)
//! using core backend verifiers and records per-proof metadata. It never mutates WSV.

#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read as _,
    io::{Error as IoError, ErrorKind as IoErrorKind},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(all(feature = "app_api", any(test, feature = "ws_integration_tests")))]
use axum::{extract::Path as AxumPath, http::StatusCode, response::IntoResponse};
use iroha_core::{
    state::{State as CoreState, WorldReadOnly},
    zk::{
        hash_proof, hash_vk, is_developer_only_backend_label, is_trusted_setup_backend_label,
        is_verifier_backend_registry_label_v1, is_verifier_readiness_claim_label, verify_backend,
        verify_backend_with_timing_checked,
    },
};
#[cfg(test)]
use iroha_crypto::Hash;
use iroha_data_model::proof::{
    ProofAttachment, ProofAttachmentList, VerifyingKeyBox, VerifyingKeyId,
};
use mv::storage::StorageReadOnly;
use norito::json;
use parking_lot::{Mutex, RwLock};
#[cfg(test)]
use sha2::{Digest as _, Sha256};
use tokio::{
    runtime::{Handle, RuntimeFlavor},
    sync::Semaphore,
    task::{self, JoinSet},
};

#[cfg(all(feature = "app_api", any(test, feature = "ws_integration_tests")))]
use crate::NoritoQuery;
use crate::{
    routing::MaybeTelemetry,
    zk_attachments::{
        ATTACHMENT_META_FILE_MAX_BYTES, open_attachment_regular_file,
        read_bounded_attachment_regular_file, validate_attachment_body_contract,
        validate_attachment_metadata_contract,
    },
    zk1::{MAX_TLV_COUNT as ZK1_MAX_TLV_COUNT, parse_tags as parse_zk1_tags},
};

#[derive(
    Debug,
    Clone,
    crate::json_macros::JsonSerialize,
    norito::derive::NoritoSerialize,
    crate::json_macros::JsonDeserialize,
    norito::derive::NoritoDeserialize,
    PartialEq,
    Eq,
)]
/// Per-proof result entry for prover reports.
pub struct ProofReportEntry {
    /// Proof backend identifier.
    pub backend: String,
    /// True if verification succeeded.
    pub ok: bool,
    /// Optional error string on failure.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Stable proof hash (hex) when available.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub proof_hash: Option<String>,
    /// Verifying key reference resolved from attachment or registry.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub vk_ref: Option<VerifyingKeyId>,
    /// Circuit identifier if resolved from the verifier registry.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub circuit_id: Option<String>,
}

#[derive(
    Debug,
    Clone,
    crate::json_macros::JsonSerialize,
    norito::derive::NoritoSerialize,
    crate::json_macros::JsonDeserialize,
    norito::derive::NoritoDeserialize,
    PartialEq,
    Eq,
)]
/// Result of processing an attachment by the non-consensus prover worker.
pub struct ProverReport {
    /// Attachment id processed.
    pub id: String,
    /// True if processing succeeded.
    pub ok: bool,
    /// Optional error string on failure.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Attachment content type.
    pub content_type: String,
    /// Attachment size in bytes.
    pub size: u64,
    /// Original creation time (ms) of the attachment.
    pub created_ms: u64,
    /// Time (ms) when this report was produced.
    pub processed_ms: u64,
    /// Wall-clock latency between attachment creation and prover processing (ms).
    #[norito(default)]
    pub latency_ms: u64,
    /// For Norito ZK1 envelopes, discovered unique TLV tags (at most 64).
    #[norito(skip_serializing_if = "Option::is_none")]
    pub zk1_tags: Option<Vec<String>>,
    /// Proof backend (when the attachment holds a single proof).
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// Verifying key reference (when the attachment holds a single proof).
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub vk_ref: Option<VerifyingKeyId>,
    /// Proof hash (hex) for single-proof attachments.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub proof_hash: Option<String>,
    /// Circuit identifier (when resolved from the verifier registry).
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub circuit_id: Option<String>,
    /// Per-proof results for attachments containing multiple proofs.
    #[norito(default)]
    #[norito(skip_serializing_if = "Vec::is_empty")]
    pub proofs: Vec<ProofReportEntry>,
}

#[derive(
    Debug,
    Clone,
    crate::json_macros::JsonSerialize,
    norito::derive::NoritoSerialize,
    crate::json_macros::JsonDeserialize,
    norito::derive::NoritoDeserialize,
    PartialEq,
    Eq,
)]
struct ProverReportSummary {
    id: String,
    ok: bool,
    #[norito(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    content_type: String,
    processed_ms: u64,
    #[norito(skip_serializing_if = "Option::is_none")]
    zk1_tags: Option<Vec<String>>,
}

#[derive(Clone)]
struct ProverCfg {
    enabled: bool,
    scan_period_secs: u64,
    reports_ttl_secs: u64,
    max_inflight: usize,
    max_scan_bytes: u64,
    max_scan_millis: u64,
    keys_dir: PathBuf,
    allowed_backends: Vec<String>,
    allowed_circuits: Vec<String>,
    state: Option<Arc<CoreState>>,
    telemetry: MaybeTelemetry,
}

static PROVER_CFG: OnceLock<RwLock<ProverCfg>> = OnceLock::new();

#[cfg(test)]
static TEST_PROCESSING_DELAY_MS: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static TEST_SNAPSHOT_LOAD_DELAY_MS: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static TEST_MAX_SCAN_MILLIS_OVERRIDE: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static MAX_INFLIGHT_OBSERVED: AtomicUsize = AtomicUsize::new(0);

/// Configure prover enable, scan period (seconds), and reports TTL (seconds) from Torii config.
#[allow(clippy::too_many_arguments)]
pub fn configure(
    enabled: bool,
    scan_period_secs: u64,
    reports_ttl_secs: u64,
    max_inflight: usize,
    max_scan_bytes: u64,
    max_scan_millis: u64,
    keys_dir: PathBuf,
    allowed_backends: Vec<String>,
    allowed_circuits: Vec<String>,
    state: Option<Arc<CoreState>>,
    telemetry: MaybeTelemetry,
) {
    let cfg = ProverCfg {
        enabled,
        scan_period_secs,
        reports_ttl_secs,
        max_inflight,
        max_scan_bytes,
        max_scan_millis,
        keys_dir,
        allowed_backends,
        allowed_circuits,
        state,
        telemetry,
    };
    if let Some(lock) = PROVER_CFG.get() {
        let mut guard = lock.write();
        *guard = cfg;
        return;
    }
    if PROVER_CFG.set(RwLock::new(cfg.clone())).is_err() {
        if let Some(lock) = PROVER_CFG.get() {
            let mut guard = lock.write();
            *guard = cfg;
        }
    }
}

fn with_cfg<R>(f: impl FnOnce(&ProverCfg) -> R) -> Option<R> {
    PROVER_CFG.get().map(|lock| {
        let guard = lock.read();
        f(&*guard)
    })
}

fn cfg_enabled() -> bool {
    with_cfg(|c| c.enabled).unwrap_or(false)
}

fn cfg_scan_period() -> Duration {
    Duration::from_secs(with_cfg(|c| c.scan_period_secs).unwrap_or(30))
}

fn cfg_reports_ttl_secs() -> u64 {
    with_cfg(|c| c.reports_ttl_secs).unwrap_or(7 * 24 * 60 * 60)
}

fn cfg_max_inflight() -> usize {
    with_cfg(|c| c.max_inflight)
        .unwrap_or(iroha_config::parameters::defaults::torii::ZK_PROVER_MAX_INFLIGHT)
        .max(1)
}

fn cfg_max_scan_bytes() -> u64 {
    with_cfg(|c| c.max_scan_bytes)
        .unwrap_or(iroha_config::parameters::defaults::torii::ZK_PROVER_MAX_SCAN_BYTES)
}

fn cfg_max_scan_millis() -> u64 {
    #[cfg(test)]
    {
        let override_millis = TEST_MAX_SCAN_MILLIS_OVERRIDE.load(Ordering::Relaxed);
        if override_millis > 0 {
            return override_millis;
        }
    }
    with_cfg(|c| c.max_scan_millis)
        .unwrap_or(iroha_config::parameters::defaults::torii::ZK_PROVER_MAX_SCAN_MILLIS)
}

fn cfg_keys_dir() -> PathBuf {
    with_cfg(|c| c.keys_dir.clone())
        .unwrap_or_else(iroha_config::parameters::defaults::torii::zk_prover_keys_dir)
}

fn cfg_allowed_backends() -> Vec<String> {
    with_cfg(|c| c.allowed_backends.clone())
        .unwrap_or_else(iroha_config::parameters::defaults::torii::zk_prover_allowed_backends)
}

fn cfg_allowed_circuits() -> Vec<String> {
    with_cfg(|c| c.allowed_circuits.clone())
        .unwrap_or_else(iroha_config::parameters::defaults::torii::zk_prover_allowed_circuits)
}

fn cfg_state() -> Option<Arc<CoreState>> {
    with_cfg(|c| c.state.clone()).flatten()
}

fn telemetry_handle() -> MaybeTelemetry {
    with_cfg(|c| c.telemetry.clone()).unwrap_or_else(MaybeTelemetry::disabled)
}

fn prover_dir() -> PathBuf {
    super::zk_attachments::base_dir().join("zk_prover")
}

fn reports_dir() -> PathBuf {
    prover_dir().join("reports")
}

fn ensure_dirs() {
    // `base_dir()` can be overridden in tests; keep directory creation keyed to the current path.
    static LAST_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    let slot = LAST_DIR.get_or_init(|| Mutex::new(None));
    let dir = reports_dir();
    let mut guard = slot.lock();
    if guard.as_ref() != Some(&dir) {
        let _ = fs::create_dir_all(&dir);
        // The first-release store uses independent summary shards. Remove the
        // obsolete generated aggregate rather than retaining attacker-amplified
        // bytes that no code reads.
        let _ = fs::remove_file(prover_dir().join("reports_index.json"));
        *guard = Some(dir);
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

const ATTACHMENT_ID_HEX_LEN: usize = 64;
const TENANT_KEY_HEX_LEN: usize = 64;
const PROOF_ATTACHMENT_BODY_MAX_BYTES_V1: u64 =
    iroha_config::parameters::defaults::torii::ZK_PROVER_ATTACHMENT_BODY_MAX_BYTES_V1;
const REPORT_FILE_MAX_BYTES: u64 = 8 * 1024 * 1024;
const REPORT_SUMMARY_FILE_MAX_BYTES: u64 = 64 * 1024;
const REPORT_SUMMARY_ERROR_MAX_BYTES: usize = 4 * 1024;
const REPORT_SUMMARY_CONTENT_TYPE_MAX_BYTES: usize = 256;
const REPORT_SUMMARY_TAG_MAX_BYTES: usize = 32;
static REPORT_SUMMARY_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AttachmentLocation {
    tenant_key: String,
    id: String,
}

fn sanitize_attachment_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() != ATTACHMENT_ID_HEX_LEN {
        return None;
    }
    if trimmed.bytes().any(|b| !b.is_ascii_hexdigit()) {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn sanitize_report_id(raw: &str) -> Option<String> {
    sanitize_attachment_id(raw)
}

fn sanitize_tenant_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() != TENANT_KEY_HEX_LEN {
        return None;
    }
    if trimmed.bytes().any(|b| !b.is_ascii_hexdigit()) {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn attachments_root_dir() -> PathBuf {
    super::zk_attachments::base_dir().join("zk_attachments")
}

fn attachment_meta_path(tenant_key: &str, id: &str) -> PathBuf {
    attachments_root_dir()
        .join(tenant_key)
        .join(format!("{}.json", id))
}

fn attachment_bin_path(tenant_key: &str, id: &str) -> PathBuf {
    attachments_root_dir()
        .join(tenant_key)
        .join(format!("{}.bin", id))
}

fn report_path_from_sanitized(id: &str) -> PathBuf {
    reports_dir().join(format!("{}.json", id))
}

fn report_index_dir() -> PathBuf {
    prover_dir().join("report_index")
}

fn report_summary_path_from_sanitized(id: &str) -> PathBuf {
    report_index_dir().join(format!("{id}.json"))
}

fn report_summary_lock() -> &'static Mutex<()> {
    REPORT_SUMMARY_LOCK.get_or_init(|| Mutex::new(()))
}

fn bounded_summary_text(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let marker = "...";
    let mut end = max_bytes.saturating_sub(marker.len());
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    let mut bounded = value[..end].to_owned();
    bounded.push_str(marker);
    bounded
}

fn report_summary_from_report(report: &ProverReport) -> ProverReportSummary {
    let zk1_tags = report.zk1_tags.as_ref().and_then(|tags| {
        let mut bounded = Vec::new();
        for tag in tags.iter().take(ZK1_MAX_TLV_COUNT) {
            let tag = bounded_summary_text(tag, REPORT_SUMMARY_TAG_MAX_BYTES);
            if !bounded.contains(&tag) {
                bounded.push(tag);
            }
        }
        (!bounded.is_empty()).then_some(bounded)
    });
    ProverReportSummary {
        id: report.id.clone(),
        ok: report.ok,
        error: report
            .error
            .as_deref()
            .map(|error| bounded_summary_text(error, REPORT_SUMMARY_ERROR_MAX_BYTES)),
        content_type: bounded_summary_text(
            &report.content_type,
            REPORT_SUMMARY_CONTENT_TYPE_MAX_BYTES,
        ),
        processed_ms: report.processed_ms,
        zk1_tags,
    }
}

fn normalize_report_summaries(raw: Vec<ProverReportSummary>) -> Vec<ProverReportSummary> {
    let mut by_id: BTreeMap<String, ProverReportSummary> = BTreeMap::new();
    for mut summary in raw {
        let Some(clean) = sanitize_report_id(&summary.id) else {
            continue;
        };
        summary.id = clean.clone();
        by_id.insert(clean, summary);
    }
    by_id.into_values().collect()
}

fn persist_report_summary_locked(summary: &ProverReportSummary) -> std::io::Result<()> {
    let Some(id) = sanitize_report_id(&summary.id) else {
        return Err(IoError::new(
            IoErrorKind::InvalidInput,
            "invalid prover report summary id",
        ));
    };
    ensure_dirs();
    fs::create_dir_all(report_index_dir())?;
    let path = report_summary_path_from_sanitized(&id);
    let tmp_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(tmp_dir)?;
    let mut normalized = summary.clone();
    normalized.id = id;
    let body = norito::json::to_json(&normalized)
        .map_err(|error| IoError::new(IoErrorKind::InvalidData, error.to_string()))?;
    if body.len() as u64 > REPORT_SUMMARY_FILE_MAX_BYTES {
        return Err(IoError::new(
            IoErrorKind::InvalidData,
            "prover report summary exceeds the hard size limit",
        ));
    }
    use std::io::Write as _;
    tmp.write_all(body.as_bytes())?;
    tmp.flush()?;
    tmp.persist(&path).map(|_| ()).map_err(|e| e.error)
}

fn persist_report_summaries_locked(summaries: &[ProverReportSummary]) -> std::io::Result<()> {
    ensure_dirs();
    fs::create_dir_all(report_index_dir())?;
    let normalized = normalize_report_summaries(summaries.to_vec());
    let desired: HashSet<String> = normalized
        .iter()
        .map(|summary| summary.id.clone())
        .collect();
    for summary in &normalized {
        persist_report_summary_locked(summary)?;
    }
    for entry in fs::read_dir(report_index_dir())? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let keep = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_suffix(".json"))
            .is_some_and(|id| desired.contains(id));
        if !keep {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn read_report_summaries_locked() -> Option<Vec<ProverReportSummary>> {
    let entries = fs::read_dir(report_index_dir()).ok()?;
    let mut summaries = Vec::new();
    for entry in entries {
        let entry = entry.ok()?;
        if !entry.file_type().ok()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_str()?;
        let Some(raw_id) = name.strip_suffix(".json") else {
            continue;
        };
        let id = sanitize_report_id(raw_id)?;
        if raw_id != id {
            return None;
        }
        let file_len = entry.metadata().ok()?.len();
        if file_len > REPORT_SUMMARY_FILE_MAX_BYTES {
            return None;
        }
        let mut reader = fs::File::open(entry.path())
            .ok()?
            .take(REPORT_SUMMARY_FILE_MAX_BYTES.saturating_add(1));
        let mut buf = Vec::new();
        reader.read_to_end(&mut buf).ok()?;
        if buf.len() as u64 > REPORT_SUMMARY_FILE_MAX_BYTES {
            return None;
        }
        let s = std::str::from_utf8(&buf).ok()?;
        let mut summary = norito::json::from_json::<ProverReportSummary>(s).ok()?;
        summary.id = id;
        summaries.push(summary);
    }
    Some(normalize_report_summaries(summaries))
}

fn rebuild_report_summaries_locked() -> Vec<ProverReportSummary> {
    let mut summaries = Vec::new();
    for id in list_report_ids() {
        if let Some(report) = load_report(&id) {
            summaries.push(report_summary_from_report(&report));
        }
    }
    let _ = persist_report_summaries_locked(&summaries);
    summaries
}

fn load_report_summaries() -> Vec<ProverReportSummary> {
    let _guard = report_summary_lock().lock();
    let mut summaries =
        read_report_summaries_locked().unwrap_or_else(rebuild_report_summaries_locked);
    let mut changed = false;
    let before = summaries.len();
    summaries.retain(|summary| report_path_from_sanitized(&summary.id).exists());
    if summaries.len() != before {
        changed = true;
    }
    let mut indexed: HashSet<String> = summaries.iter().map(|summary| summary.id.clone()).collect();
    for id in list_report_ids() {
        if indexed.insert(id.clone())
            && let Some(report) = load_report(&id)
        {
            summaries.push(report_summary_from_report(&report));
            changed = true;
        }
    }
    if changed {
        let _ = persist_report_summaries_locked(&summaries);
    }
    normalize_report_summaries(summaries)
}

fn upsert_report_summary(report: &ProverReport) -> std::io::Result<()> {
    let _guard = report_summary_lock().lock();
    let summary = report_summary_from_report(report);
    persist_report_summary_locked(&summary)
}

fn remove_report_summary(id: &str) {
    let Some(clean) = sanitize_report_id(id) else {
        return;
    };
    let _guard = report_summary_lock().lock();
    let _ = fs::remove_file(report_summary_path_from_sanitized(&clean));
}

#[cfg(all(feature = "app_api", any(test, feature = "ws_integration_tests")))]
fn filter_report_summary(
    summary: &ProverReportSummary,
    q: &ProverListQuery,
    requested_id: Option<&str>,
    ok_req: bool,
    failed_req: bool,
) -> bool {
    if let Some(req_id) = requested_id {
        if summary.id != req_id {
            return false;
        }
    }
    if let Some(ct) = q.content_type.as_deref() {
        if !summary.content_type.contains(ct) {
            return false;
        }
    }
    if let Some(tag) = q.has_tag.as_deref() {
        let has_tag = summary
            .zk1_tags
            .as_ref()
            .map(|tags| tags.iter().any(|existing| existing == tag))
            .unwrap_or(false);
        if !has_tag {
            return false;
        }
    }
    if !q.since_ms.map_or(true, |th| summary.processed_ms >= th) {
        return false;
    }
    if !q.before_ms.map_or(true, |th| summary.processed_ms <= th) {
        return false;
    }
    match (ok_req, failed_req) {
        (true, false) => summary.ok,
        (false, true) => !summary.ok,
        _ => true,
    }
}

#[cfg(all(feature = "app_api", any(test, feature = "ws_integration_tests")))]
fn validate_zk1_tag_filter(q: &ProverListQuery) -> Result<(), &'static str> {
    let Some(tag) = q.has_tag.as_deref() else {
        return Ok(());
    };
    if tag.len() == 4 && tag.as_bytes().iter().all(u8::is_ascii_graphic) {
        Ok(())
    } else {
        Err("invalid ZK1 tag filter (expected exactly four printable ASCII characters)")
    }
}

fn list_attachment_locations() -> Vec<AttachmentLocation> {
    let mut locs = Vec::new();
    if let Ok(rd) = fs::read_dir(attachments_root_dir()) {
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let file_name = e.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let Some(tenant_key) = sanitize_tenant_key(name) else {
                continue;
            };
            if let Ok(trd) = fs::read_dir(attachments_root_dir().join(&tenant_key)) {
                for te in trd.flatten() {
                    if !te.file_type().is_ok_and(|file_type| file_type.is_file()) {
                        continue;
                    }
                    let file_name = te.file_name();
                    let Some(tname) = file_name.to_str() else {
                        continue;
                    };
                    let Some(id) = tname.strip_suffix(".json") else {
                        continue;
                    };
                    let Some(clean) = sanitize_attachment_id(id) else {
                        continue;
                    };
                    locs.push(AttachmentLocation {
                        tenant_key: tenant_key.clone(),
                        id: clean,
                    });
                }
            }
        }
    }
    locs.sort();
    locs
}

fn find_attachment_location(id: &str) -> Option<AttachmentLocation> {
    let clean = sanitize_attachment_id(id)?;
    list_attachment_locations()
        .into_iter()
        .find(|location| location.id == clean)
}

fn load_attachment_meta(loc: &AttachmentLocation) -> Option<super::zk_attachments::AttachmentMeta> {
    let path = attachment_meta_path(&loc.tenant_key, &loc.id);
    let buf = read_bounded_attachment_regular_file(&path, ATTACHMENT_META_FILE_MAX_BYTES).ok()?;
    let s = std::str::from_utf8(&buf).ok()?;
    norito::json::from_json::<super::zk_attachments::AttachmentMeta>(s).ok()
}

struct AttachmentBodyLoad {
    observed_size: u64,
    bytes_read: u64,
    body: Result<Vec<u8>, String>,
}

enum AttachmentBodyLoadOutcome {
    Loaded(AttachmentBodyLoad),
    DeferredForByteBudget { required_bytes: u64 },
}

struct AttachmentSnapshot {
    meta: super::zk_attachments::AttachmentMeta,
    body_load: AttachmentBodyLoad,
}

enum AttachmentSnapshotLoad {
    Ready(AttachmentSnapshot),
    DeferredForByteBudget { required_bytes: u64 },
}

fn load_attachment_body_with_read_budget(
    loc: &AttachmentLocation,
    read_budget: u64,
) -> Option<AttachmentBodyLoadOutcome> {
    let path = attachment_bin_path(&loc.tenant_key, &loc.id);
    let (file, opened_metadata) = match open_attachment_regular_file(&path) {
        Ok(opened) => opened,
        Err(error) => {
            return Some(AttachmentBodyLoadOutcome::Loaded(AttachmentBodyLoad {
                observed_size: 0,
                bytes_read: 0,
                body: Err(format!(
                    "failed to securely open proof attachment body: {error}"
                )),
            }));
        }
    };
    let observed_size = opened_metadata.len();
    if observed_size > PROOF_ATTACHMENT_BODY_MAX_BYTES_V1 {
        return Some(AttachmentBodyLoadOutcome::Loaded(AttachmentBodyLoad {
            observed_size,
            bytes_read: 0,
            body: Err(format!(
                "proof attachment body is {observed_size} bytes, exceeding the {PROOF_ATTACHMENT_BODY_MAX_BYTES_V1}-byte first-release limit"
            )),
        }));
    }
    if observed_size > read_budget {
        return Some(AttachmentBodyLoadOutcome::DeferredForByteBudget {
            required_bytes: observed_size,
        });
    }

    // Read from this one opened file description and never reopen the path.
    // Limiting the read to the opened size makes aggregate accounting exact;
    // a concurrent grow/shrink is detected from descriptor metadata below.
    let mut reader = file.take(observed_size);
    let mut bytes = Vec::with_capacity(usize::try_from(observed_size).ok()?);
    if let Err(error) = reader.read_to_end(&mut bytes) {
        let bytes_read = u64::try_from(bytes.len()).ok()?;
        return Some(AttachmentBodyLoadOutcome::Loaded(AttachmentBodyLoad {
            observed_size,
            bytes_read,
            body: Err(format!("failed to read proof attachment body: {error}")),
        }));
    }
    let read_size = u64::try_from(bytes.len()).ok()?;
    let final_size = match reader.get_ref().metadata() {
        Ok(metadata) => metadata.len(),
        Err(error) => {
            return Some(AttachmentBodyLoadOutcome::Loaded(AttachmentBodyLoad {
                observed_size: read_size,
                bytes_read: read_size,
                body: Err(format!(
                    "failed to re-inspect opened proof attachment body: {error}"
                )),
            }));
        }
    };
    if read_size != observed_size || final_size != observed_size {
        return Some(AttachmentBodyLoadOutcome::Loaded(AttachmentBodyLoad {
            observed_size: final_size,
            bytes_read: read_size,
            body: Err(format!(
                "proof attachment body changed size while being read: opened {observed_size}, read {read_size}, final {final_size}"
            )),
        }));
    }
    Some(AttachmentBodyLoadOutcome::Loaded(AttachmentBodyLoad {
        observed_size,
        bytes_read: read_size,
        body: Ok(bytes),
    }))
}

#[cfg(test)]
fn load_attachment_body(loc: &AttachmentLocation) -> Option<AttachmentBodyLoad> {
    match load_attachment_body_with_read_budget(loc, PROOF_ATTACHMENT_BODY_MAX_BYTES_V1)? {
        AttachmentBodyLoadOutcome::Loaded(body_load) => Some(body_load),
        AttachmentBodyLoadOutcome::DeferredForByteBudget { .. } => {
            unreachable!("the intrinsic body ceiling is a sufficient direct-load read budget")
        }
    }
}

fn load_attachment_snapshot(
    loc: &AttachmentLocation,
    read_budget: u64,
) -> Option<AttachmentSnapshotLoad> {
    let meta = load_attachment_meta(loc)?;
    let snapshot_load = match load_attachment_body_with_read_budget(loc, read_budget)? {
        AttachmentBodyLoadOutcome::Loaded(body_load) => {
            AttachmentSnapshotLoad::Ready(AttachmentSnapshot { meta, body_load })
        }
        AttachmentBodyLoadOutcome::DeferredForByteBudget { required_bytes } => {
            AttachmentSnapshotLoad::DeferredForByteBudget { required_bytes }
        }
    };
    #[cfg(test)]
    {
        let delay = TEST_SNAPSHOT_LOAD_DELAY_MS.load(AtomicOrdering::Relaxed);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
    }
    Some(snapshot_load)
}

fn save_report(rep: &ProverReport) -> std::io::Result<()> {
    let Some(id) = sanitize_report_id(&rep.id) else {
        return Err(IoError::new(
            IoErrorKind::InvalidInput,
            "invalid prover report id",
        ));
    };
    ensure_dirs();
    let path = report_path_from_sanitized(&id);
    let tmp_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(tmp_dir)?;
    let s = norito::json::to_json_pretty(rep).unwrap_or_else(|_| "{}".into());
    use std::io::Write as _;
    tmp.write_all(s.as_bytes())?;
    tmp.flush()?;
    tmp.persist(&path).map(|_| ()).map_err(|e| e.error)?;
    upsert_report_summary(rep)?;
    Ok(())
}

fn load_report(id: &str) -> Option<ProverReport> {
    let clean = sanitize_report_id(id)?;
    let path = report_path_from_sanitized(&clean);
    let file_len = fs::metadata(&path).ok()?.len();
    if file_len > REPORT_FILE_MAX_BYTES {
        iroha_logger::warn!(
            %clean,
            file_len,
            max = REPORT_FILE_MAX_BYTES,
            "Skipping oversized prover report file"
        );
        return None;
    }
    let f = fs::File::open(path).ok()?;
    let mut reader = f.take(REPORT_FILE_MAX_BYTES.saturating_add(1));
    let mut buf = Vec::new();
    reader.read_to_end(&mut buf).ok()?;
    if (buf.len() as u64) > REPORT_FILE_MAX_BYTES {
        iroha_logger::warn!(
            %clean,
            read_len = buf.len(),
            max = REPORT_FILE_MAX_BYTES,
            "Skipping oversized prover report payload"
        );
        return None;
    }
    let s = std::str::from_utf8(&buf).ok()?;
    let mut report = norito::json::from_json::<ProverReport>(s).ok()?;
    // Normalize persisted ids defensively so lookups remain canonical.
    report.id = clean;
    Some(report)
}

fn list_report_ids() -> Vec<String> {
    let mut ids = Vec::new();
    if let Ok(rd) = fs::read_dir(reports_dir()) {
        for e in rd.flatten() {
            if let Some(name) = e.file_name().to_str() {
                if let Some(id) = name.strip_suffix(".json") {
                    if let Some(clean) = sanitize_report_id(id) {
                        ids.push(clean);
                    }
                }
            }
        }
    }
    ids
}

fn delete_report_files(id: &str) {
    if let Some(clean) = sanitize_report_id(id) {
        let _ = fs::remove_file(report_path_from_sanitized(&clean));
        remove_report_summary(&clean);
    }
}

fn record_prover_metrics(report: &ProverReport) {
    let telemetry = telemetry_handle();
    let status_label = if report.ok { "ok" } else { "error" };
    telemetry.with_metrics(|tel| {
        tel.observe_torii_zk_prover(
            status_label,
            report.content_type.as_str(),
            report.size,
            report.latency_ms,
        );
    });
}

/// Garbage collect reports older than configured TTL. Returns number of deleted reports.
pub fn gc_reports_once() -> usize {
    ensure_dirs();
    let ttl = Duration::from_secs(cfg_reports_ttl_secs());
    let now = now_ms();
    let ttl_ms = ttl.as_millis() as u64;
    let mut deleted = 0usize;
    let _guard = report_summary_lock().lock();
    let summaries = read_report_summaries_locked().unwrap_or_else(rebuild_report_summaries_locked);
    for summary in summaries {
        let age_ms = now.saturating_sub(summary.processed_ms);
        if age_ms > ttl_ms {
            let _ = fs::remove_file(report_path_from_sanitized(&summary.id));
            let _ = fs::remove_file(report_summary_path_from_sanitized(&summary.id));
            deleted += 1;
        }
    }
    if deleted > 0 {
        let telemetry = telemetry_handle();
        telemetry.with_metrics(|tel| tel.inc_torii_zk_prover_gc(deleted as u64));
    }
    deleted
}

#[derive(Clone)]
struct ProverContext {
    keys_dir: PathBuf,
    allowed_backends: Vec<String>,
    allowed_circuits: Vec<String>,
    state: Option<Arc<CoreState>>,
}

fn backend_allowed(backend: &str, allowlist: &[String]) -> bool {
    !is_trusted_setup_backend_label(backend)
        && !is_developer_only_backend_label(backend)
        && !is_verifier_readiness_claim_label(backend)
        && !is_unsupported_stark_fri_backend_label(backend)
        && is_verifier_backend_registry_label_v1(backend)
        && (allowlist.is_empty() || allowlist.iter().any(|allowed| backend.starts_with(allowed)))
}

fn is_unsupported_stark_fri_backend_label(backend: &str) -> bool {
    backend.starts_with(iroha_data_model::zk::ZK_BACKEND_STARK_FRI_V1)
        && !iroha_data_model::zk::is_stark_fri_v1_backend_label(backend)
}

fn circuit_allowed(circuit_id: &str, allowlist: &[String]) -> bool {
    allowlist.is_empty()
        || allowlist
            .iter()
            .any(|allowed| circuit_id.starts_with(allowed))
}

fn sanitize_vk_component(component: &str) -> String {
    let mut out = String::with_capacity(component.len());
    for ch in component.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() { "_".to_string() } else { out }
}

fn vk_store_path(keys_dir: &Path, id: &VerifyingKeyId) -> PathBuf {
    let backend = sanitize_vk_component(id.backend.as_ref());
    let name = sanitize_vk_component(&id.name);
    keys_dir.join(format!("{backend}__{name}.vk"))
}

fn load_vk_bytes(keys_dir: &Path, id: &VerifyingKeyId) -> Result<Vec<u8>, String> {
    let path = vk_store_path(keys_dir, id);
    fs::read(&path).map_err(|err| {
        format!(
            "failed to read verifying key bytes at {}: {err}",
            path.display()
        )
    })
}

fn decode_norito_attachments(body: &[u8]) -> Result<Vec<ProofAttachment>, String> {
    let list_err = match norito::decode_canonical::<ProofAttachmentList>(body) {
        Ok(list) => return Ok(list.into_vec()),
        Err(err) => err.to_string(),
    };
    let single_err = match norito::decode_canonical::<ProofAttachment>(body) {
        Ok(single) => return Ok(vec![single]),
        Err(err) => err.to_string(),
    };
    Err(format!(
        "norito decode failed (list: {list_err}, single: {single_err})"
    ))
}

fn decode_json_attachments(body: &[u8]) -> Result<Vec<ProofAttachment>, String> {
    let list_err = match norito::json::from_slice::<ProofAttachmentList>(body) {
        Ok(list) => return Ok(list.into_vec()),
        Err(err) => err.to_string(),
    };
    let single_err = match norito::json::from_slice::<ProofAttachment>(body) {
        Ok(single) => return Ok(vec![single]),
        Err(err) => err.to_string(),
    };
    Err(format!(
        "json decode failed (canonical list: {list_err}, single: {single_err})"
    ))
}

fn decode_proof_attachments(
    content_type: &str,
    body: &[u8],
) -> Result<Vec<ProofAttachment>, String> {
    if u64::try_from(body.len()).map_or(true, |size| size > PROOF_ATTACHMENT_BODY_MAX_BYTES_V1) {
        return Err(format!(
            "proof attachment body exceeds the {PROOF_ATTACHMENT_BODY_MAX_BYTES_V1}-byte first-release limit"
        ));
    }

    match super::utils::strict_typed_content_format(content_type) {
        Some(super::utils::TypedRequestContentFormat::Norito) => {
            if body.len() >= 4 && &body[..4] == b"ZK1\0" {
                return match parse_zk1_tags(body) {
                    Ok(_) => {
                        Err("unsupported ZK1 envelope (expected ProofAttachment payload)".into())
                    }
                    Err(err) => Err(err),
                };
            }
            decode_norito_attachments(body).map_err(|err| format!("norito decode error: {err}"))
        }
        Some(super::utils::TypedRequestContentFormat::Json) => {
            decode_json_attachments(body).map_err(|err| format!("json decode error: {err}"))
        }
        None if super::utils::is_parameter_free_media_type(
            content_type,
            "application",
            "x-zk1",
        ) =>
        {
            match parse_zk1_tags(body) {
                Ok(_) => Err("unsupported ZK1 envelope (expected ProofAttachment payload)".into()),
                Err(err) => Err(err),
            }
        }
        None => Err(format!(
            "unsupported proof attachment content type: {content_type}"
        )),
    }
}

fn process_proof_attachment(ctx: &ProverContext, attachment: &ProofAttachment) -> ProofReportEntry {
    let backend = attachment.backend.clone();
    let backend_str = backend.as_str();
    let proof_hash = Some(hex::encode(hash_proof(&attachment.proof)));
    let mut errors = Vec::new();
    let resolved_vk_ref = attachment.vk_ref.clone();
    let mut circuit_id: Option<String> = None;

    if attachment.proof.backend.as_str() != backend_str {
        errors.push("proof backend does not match attachment backend".into());
    }
    if attachment.proof.bytes.is_empty() {
        errors.push("proof bytes are empty".into());
    }
    if is_trusted_setup_backend_label(backend_str) {
        errors.push(format!(
            "trusted-setup backend `{backend_str}` is not supported"
        ));
    } else if is_developer_only_backend_label(backend_str) {
        errors.push(format!(
            "developer-only backend `{backend_str}` is not supported"
        ));
    } else if !backend_allowed(backend_str, &ctx.allowed_backends) {
        errors.push(format!("backend `{backend_str}` not allowed"));
    }
    if crate::is_stark_fri_v1_backend(backend_str) {
        if let Some(state) = ctx.state.as_ref() {
            if !state.zk_snapshot().stark.enabled {
                errors.push("stark verification is disabled in node configuration".into());
            }
        }
    }

    let vk_id = &attachment.vk_ref;
    if vk_id.backend.as_str() != backend_str {
        errors.push(format!(
            "vk_ref backend `{}` does not match proof backend `{backend_str}`",
            vk_id.backend
        ));
    }
    if !errors.is_empty() {
        return ProofReportEntry {
            backend,
            ok: false,
            error: Some(errors.join("; ")),
            proof_hash,
            vk_ref: Some(resolved_vk_ref),
            circuit_id,
        };
    }

    let mut vk_box: Option<VerifyingKeyBox> = None;
    let state = match ctx.state.as_ref() {
        Some(state) => state,
        None => {
            errors.push("verifying key lookup requires core state".into());
            return ProofReportEntry {
                backend,
                ok: false,
                error: Some(errors.join("; ")),
                proof_hash,
                vk_ref: Some(resolved_vk_ref),
                circuit_id,
            };
        }
    };
    let world = state.world_view();
    let record = match world.verifying_keys().get(vk_id) {
        Some(record) => record.clone(),
        None => {
            errors.push("verifying key not found in registry".into());
            return ProofReportEntry {
                backend,
                ok: false,
                error: Some(errors.join("; ")),
                proof_hash,
                vk_ref: Some(resolved_vk_ref),
                circuit_id,
            };
        }
    };
    if !record.is_active() {
        errors.push("verifying key is not active".into());
    }
    if record.max_proof_bytes > 0 && attachment.proof.bytes.len() > record.max_proof_bytes as usize
    {
        errors.push(format!(
            "proof exceeds max_proof_bytes {}",
            record.max_proof_bytes
        ));
    }
    if let Some(commitment) = attachment.vk_commitment
        && commitment != record.commitment
    {
        errors.push("vk_commitment does not match registry commitment".into());
    }
    circuit_id = Some(record.circuit_id.clone());
    if let Some(key) = record.key.clone() {
        if key.backend.as_str() != backend_str {
            errors.push("verifying key backend does not match proof backend".into());
        } else {
            vk_box = Some(key);
        }
    } else {
        match load_vk_bytes(&ctx.keys_dir, vk_id) {
            Ok(bytes) => {
                if record.vk_len > 0 && bytes.len() != record.vk_len as usize {
                    errors.push(format!(
                        "verifying key length {} does not match registry vk_len {}",
                        bytes.len(),
                        record.vk_len
                    ));
                }
                vk_box = Some(VerifyingKeyBox::new(backend.clone(), bytes));
            }
            Err(err) => errors.push(err),
        }
    }
    if let Some(vk_box) = vk_box.as_ref() {
        if vk_box.bytes.is_empty() {
            errors.push("verifying key bytes are empty".into());
        } else {
            let vk_hash = hash_vk(vk_box);
            if vk_hash != record.commitment {
                errors.push("verifying key bytes do not match registry commitment".into());
            }
        }
    }

    if !ctx.allowed_circuits.is_empty() {
        match circuit_id.as_deref() {
            Some(circuit) if circuit_allowed(circuit, &ctx.allowed_circuits) => {}
            Some(circuit) => errors.push(format!("circuit `{circuit}` not allowed")),
            None => errors.push("circuit_id unavailable for allowlist".into()),
        }
    }

    if errors.is_empty() {
        match vk_box.as_ref() {
            Some(vk_box) => {
                let verified = if let Some(state) = ctx.state.as_ref() {
                    let zk = state.zk_snapshot();
                    verify_backend_with_timing_checked(
                        backend_str,
                        &attachment.proof,
                        Some(vk_box),
                        &zk,
                    )
                    .ok
                } else {
                    verify_backend(backend_str, &attachment.proof, Some(vk_box))
                };
                if !verified {
                    errors.push("verification failed".into());
                }
            }
            None => errors.push("verifying key bytes missing".into()),
        }
    }

    let ok = errors.is_empty();
    ProofReportEntry {
        backend,
        ok,
        error: if ok { None } else { Some(errors.join("; ")) },
        proof_hash,
        vk_ref: Some(resolved_vk_ref),
        circuit_id,
    }
}

/// Process a single attachment id, emitting a report if not present yet.
pub fn process_attachment_once(id: &str) -> Option<ProverReport> {
    let clean = sanitize_attachment_id(id)?;
    let loc = find_attachment_location(&clean)?;
    process_attachment_once_at(&loc)
}

fn process_attachment_once_at(loc: &AttachmentLocation) -> Option<ProverReport> {
    if report_path_from_sanitized(&loc.id).exists() {
        return load_report(&loc.id);
    }

    match load_attachment_snapshot(loc, PROOF_ATTACHMENT_BODY_MAX_BYTES_V1)? {
        AttachmentSnapshotLoad::Ready(snapshot) => process_attachment_snapshot_at(loc, snapshot),
        AttachmentSnapshotLoad::DeferredForByteBudget { .. } => {
            unreachable!("the intrinsic body ceiling is a sufficient direct-load read budget")
        }
    }
}

fn validate_attachment_snapshot<'a>(
    loc: &AttachmentLocation,
    meta: &super::zk_attachments::AttachmentMeta,
    body_load: &'a AttachmentBodyLoad,
) -> Result<&'a [u8], String> {
    let body = body_load
        .body
        .as_deref()
        .map_err(std::clone::Clone::clone)?;
    if meta.size != body_load.observed_size {
        return Err(format!(
            "proof attachment metadata size {} does not match the actual {}-byte body",
            meta.size, body_load.observed_size
        ));
    }
    validate_attachment_metadata_contract(meta, &loc.tenant_key, &loc.id)?;
    validate_attachment_body_contract(meta, body)?;
    Ok(body)
}

fn process_attachment_snapshot_at(
    loc: &AttachmentLocation,
    snapshot: AttachmentSnapshot,
) -> Option<ProverReport> {
    // A direct request and the background scan may race. The immutable
    // snapshot is discarded if either side already committed the report.
    if report_path_from_sanitized(&loc.id).exists() {
        return load_report(&loc.id);
    }
    let AttachmentSnapshot { meta, body_load } = snapshot;
    let validated_body = validate_attachment_snapshot(loc, &meta, &body_load);
    let zk1_tags = validated_body.as_ref().ok().and_then(|body| {
        if body.len() >= 4 && &body[..4] == b"ZK1\0" {
            parse_zk1_tags(body).ok()
        } else {
            None
        }
    });
    let ctx = ProverContext {
        keys_dir: cfg_keys_dir(),
        allowed_backends: cfg_allowed_backends(),
        allowed_circuits: cfg_allowed_circuits(),
        state: cfg_state(),
    };
    let mut proofs: Vec<ProofReportEntry> = Vec::new();
    let (ok, err, backend, vk_ref, proof_hash, circuit_id) =
        match validated_body.and_then(|body| decode_proof_attachments(&meta.content_type, body)) {
            Ok(attachments) => {
                if attachments.is_empty() {
                    (
                        false,
                        Some("empty proof attachment list".into()),
                        None,
                        None,
                        None,
                        None,
                    )
                } else {
                    for attachment in attachments {
                        proofs.push(process_proof_attachment(&ctx, &attachment));
                    }
                    let failures: Vec<_> = proofs.iter().filter(|p| !p.ok).collect();
                    let ok = failures.is_empty();
                    let err = if ok {
                        None
                    } else {
                        let first = failures
                            .first()
                            .and_then(|p| p.error.clone())
                            .unwrap_or_else(|| "verification failed".into());
                        Some(format!(
                            "{} of {} proofs failed: {}",
                            failures.len(),
                            proofs.len(),
                            first
                        ))
                    };
                    let (backend, vk_ref, proof_hash, circuit_id) = if proofs.len() == 1 {
                        let entry = &proofs[0];
                        (
                            Some(entry.backend.clone()),
                            entry.vk_ref.clone(),
                            entry.proof_hash.clone(),
                            entry.circuit_id.clone(),
                        )
                    } else {
                        (None, None, None, None)
                    };
                    if proofs.len() == 1 {
                        proofs.clear();
                    }
                    (ok, err, backend, vk_ref, proof_hash, circuit_id)
                }
            }
            Err(err) => (false, Some(err), None, None, None, None),
        };
    #[cfg(test)]
    {
        use std::time::Duration;
        let delay = TEST_PROCESSING_DELAY_MS.load(AtomicOrdering::Relaxed);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
    }
    let processed_ms = now_ms();
    let latency_ms = processed_ms.saturating_sub(meta.created_ms);
    let rep = ProverReport {
        id: loc.id.clone(),
        ok,
        error: err,
        content_type: meta.content_type,
        size: body_load.observed_size,
        created_ms: meta.created_ms,
        processed_ms,
        latency_ms,
        zk1_tags,
        backend,
        vk_ref,
        proof_hash,
        circuit_id,
        proofs,
    };
    let _ = save_report(&rep);
    record_prover_metrics(&rep);
    Some(rep)
}

/// Scan all known attachments once, generating missing reports.
#[derive(Debug, Clone, Default)]
struct ScanStats {
    processed_reports: usize,
    bytes_processed: u64,
    duration_ms: u64,
    remaining_pending: u64,
    budget_exhausted: Option<&'static str>,
}

async fn run_budgeted_scan() -> ScanStats {
    ensure_dirs();
    let telemetry = telemetry_handle();
    let mut pending: Vec<AttachmentLocation> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    for loc in list_attachment_locations() {
        if report_path_from_sanitized(&loc.id).exists() {
            continue;
        }
        if seen_ids.insert(loc.id.clone()) {
            pending.push(loc);
        }
    }

    let mut remaining = pending.len() as u64;
    telemetry.with_metrics(|tel| tel.set_torii_zk_prover_pending(remaining));

    let max_bytes = cfg_max_scan_bytes();
    let max_millis = cfg_max_scan_millis();
    let max_inflight = cfg_max_inflight();

    let semaphore = Arc::new(Semaphore::new(max_inflight));
    let inflight = Arc::new(AtomicU64::new(0));
    let start = std::time::Instant::now();
    let mut budget_reason: Option<&'static str> = None;
    let mut byte_deferred = false;
    let mut bytes_processed = 0u64;
    let mut processed_reports = 0usize;
    let mut join_set = JoinSet::new();

    for loc in pending {
        while join_set.len() >= max_inflight {
            let Some(res) = join_set.join_next().await else {
                break;
            };
            match res {
                Ok(Ok(true)) => processed_reports += 1,
                Ok(Ok(false)) => {}
                Ok(Err(err)) => {
                    iroha_logger::warn!(%err, "Background prover attachment processing failed");
                }
                Err(err) => {
                    iroha_logger::warn!(%err, "Background prover task join failed");
                }
            }
            if start.elapsed().as_millis() as u64 >= max_millis {
                budget_reason = Some("time");
                break;
            }
        }
        if budget_reason.is_some() {
            break;
        }
        if start.elapsed().as_millis() as u64 >= max_millis {
            budget_reason = Some("time");
            break;
        }

        let remaining_read_budget = max_bytes.saturating_sub(bytes_processed);
        let snapshot_loc = loc.clone();
        let snapshot_load = match task::spawn_blocking(move || {
            load_attachment_snapshot(&snapshot_loc, remaining_read_budget)
        })
        .await
        {
            Ok(snapshot_load) => snapshot_load,
            Err(error) => {
                iroha_logger::warn!(%error, "Background prover snapshot load failed");
                continue;
            }
        };
        let crossed_time_budget = start.elapsed().as_millis() as u64 >= max_millis;
        let Some(snapshot_load) = snapshot_load else {
            remaining = remaining.saturating_sub(1);
            telemetry.with_metrics(|tel| tel.set_torii_zk_prover_pending(remaining));
            if crossed_time_budget {
                budget_reason = Some("time");
                break;
            }
            continue;
        };
        let snapshot = match snapshot_load {
            AttachmentSnapshotLoad::Ready(snapshot) => snapshot,
            AttachmentSnapshotLoad::DeferredForByteBudget { required_bytes } => {
                let _ = required_bytes;
                byte_deferred = true;
                if crossed_time_budget {
                    budget_reason = Some("time");
                    break;
                }
                // Do not let one large entry head-of-line block smaller later
                // entries that still fit the aggregate read budget.
                continue;
            }
        };
        let bytes_read = snapshot.body_load.bytes_read;
        if bytes_read > remaining_read_budget {
            iroha_logger::error!(
                bytes_read,
                remaining_read_budget,
                "bounded attachment snapshot exceeded its assigned read budget"
            );
            byte_deferred = true;
            continue;
        }

        bytes_processed = bytes_processed.saturating_add(bytes_read);
        remaining = remaining.saturating_sub(1);
        telemetry.with_metrics(|tel| tel.set_torii_zk_prover_pending(remaining));

        let permit = match semaphore.clone().acquire_owned().await {
            Ok(permit) => permit,
            Err(_) => break,
        };
        let inflight = inflight.clone();
        let telemetry_clone = telemetry.clone();
        let loc_owned = loc;
        join_set.spawn(async move {
            let prev = inflight.fetch_add(1, Ordering::SeqCst) + 1;
            telemetry_clone.with_metrics(|tel| tel.set_torii_zk_prover_inflight(prev));
            #[cfg(test)]
            {
                MAX_INFLIGHT_OBSERVED.fetch_max(prev as usize, AtomicOrdering::SeqCst);
            }
            let result =
                task::spawn_blocking(move || process_attachment_snapshot_at(&loc_owned, snapshot))
                    .await
                    .map_err(|err| err.to_string())?;
            drop(permit);
            let after = inflight.fetch_sub(1, Ordering::SeqCst) - 1;
            telemetry_clone.with_metrics(|tel| tel.set_torii_zk_prover_inflight(after));
            Ok::<_, String>(result.is_some())
        });
        if crossed_time_budget {
            // The body bytes have already been read and charged. Complete
            // this immutable snapshot once, then stop scheduling new work.
            budget_reason = Some("time");
            break;
        }
    }

    while let Some(res) = join_set.join_next().await {
        match res {
            Ok(Ok(true)) => processed_reports += 1,
            Ok(Ok(false)) => {}
            Ok(Err(err)) => {
                iroha_logger::warn!(%err, "Background prover attachment processing failed");
            }
            Err(err) => {
                iroha_logger::warn!(%err, "Background prover task join failed");
            }
        }
    }

    if budget_reason.is_none() && byte_deferred {
        budget_reason = Some("bytes");
    }

    telemetry.with_metrics(|tel| {
        tel.set_torii_zk_prover_inflight(0);
        tel.set_torii_zk_prover_pending(remaining);
        tel.record_torii_zk_prover_scan(bytes_processed, start.elapsed().as_millis() as u64);
    });
    if let Some(reason) = budget_reason {
        telemetry.with_metrics(|tel| tel.inc_torii_zk_prover_budget_exhausted(reason));
    }

    ScanStats {
        processed_reports,
        bytes_processed,
        duration_ms: start.elapsed().as_millis() as u64,
        remaining_pending: remaining,
        budget_exhausted: budget_reason,
    }
}

fn block_on_scan() -> ScanStats {
    Handle::try_current().map_or_else(
        |_| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create runtime")
                .block_on(run_budgeted_scan())
        },
        |handle| match handle.runtime_flavor() {
            RuntimeFlavor::MultiThread => {
                let handle = handle.clone();
                task::block_in_place(|| handle.block_on(run_budgeted_scan()))
            }
            RuntimeFlavor::CurrentThread => {
                drop(handle);
                thread::spawn(|| {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("create runtime")
                        .block_on(run_budgeted_scan())
                })
                .join()
                .expect("run_budgeted_scan panicked")
            }
            _ => {
                // Future runtime flavors fallback to multi-thread semantics.
                let handle = handle.clone();
                task::block_in_place(|| handle.block_on(run_budgeted_scan()))
            }
        },
    )
}

/// Run a single scan synchronously, returning the number of new reports created.
pub fn scan_once() -> usize {
    block_on_scan().processed_reports
}

/// Start background scan worker when enabled. No-op if disabled.
pub fn start_worker() {
    if !cfg_enabled() {
        return;
    }
    ensure_dirs();
    let period = cfg_scan_period();
    tokio::spawn(async move {
        loop {
            let stats = run_budgeted_scan().await;
            if let Some(reason) = stats.budget_exhausted {
                iroha_logger::warn!(%reason, processed = stats.processed_reports, bytes = stats.bytes_processed, "Background prover scan hit budget");
            }
            let _ = task::spawn_blocking(gc_reports_once).await;
            tokio::time::sleep(period).await;
        }
    });
}

// ---------------- Report-store test adapters ----------------
//
// These helpers used to compile as dormant public HTTP handlers even though
// no production router mounted them. Keep the query/render coverage in unit
// tests without shipping an unauthenticated administrative surface. The
// adapters compile only for unit tests or the explicit integration-test
// feature. Any future report API must be declared in the route catalog with
// `RequiredApiToken` before it is compiled for production.

#[cfg(all(feature = "app_api", any(test, feature = "ws_integration_tests")))]
#[derive(
    Debug, Default, Clone, crate::json_macros::JsonDeserialize, norito::derive::NoritoDeserialize,
)]
/// Optional filters and options for listing prover reports (app-facing API).
pub struct ProverListQuery {
    /// Only successful reports when true.
    pub ok_only: Option<bool>,
    /// Only failed reports when true.
    pub failed_only: Option<bool>,
    /// Exact report id (hex) to match.
    pub id: Option<String>,
    /// Substring match on content type.
    pub content_type: Option<String>,
    /// Require a ZK1 TLV tag to be present. Must be exactly four printable ASCII bytes (e.g., "PROF").
    pub has_tag: Option<String>,
    /// Maximum number of results to return.
    pub limit: Option<u32>,
    /// Return only reports with processed_ms >= since_ms.
    pub since_ms: Option<u64>,
    /// Return only reports with processed_ms <= before_ms.
    pub before_ms: Option<u64>,
    /// When true, return only report ids (array of strings) instead of full objects.
    pub ids_only: Option<bool>,
    /// Result ordering: "asc" (default) or "desc" by processed_ms.
    pub order: Option<String>,
    /// Offset to apply after ordering and filtering (server-side paging).
    pub offset: Option<u32>,
    /// Convenience: alias for `failed_only=true` (errors are reports with ok=false).
    pub errors_only: Option<bool>,
    /// Projection: when true, return only `{ id, error }` objects for reports with `ok=false`.
    pub messages_only: Option<bool>,
    /// Convenience: when true, return only the latest report (by processed_ms) after filters.
    pub latest: Option<bool>,
}

#[cfg(all(feature = "app_api", any(test, feature = "ws_integration_tests")))]
/// GET /v1/zk/prover/reports — list prover reports with optional filters.
pub async fn handle_list_reports(
    NoritoQuery(q): NoritoQuery<ProverListQuery>,
) -> impl IntoResponse {
    let ok_req = q.ok_only.unwrap_or(false);
    let failed_req = q.failed_only.unwrap_or(false)
        || q.errors_only.unwrap_or(false)
        || q.messages_only.unwrap_or(false);
    if let Err(message) = validate_zk1_tag_filter(&q) {
        return (StatusCode::BAD_REQUEST, message).into_response();
    }
    let requested_id = if let Some(id) = q.id.as_deref() {
        let Some(clean) = sanitize_report_id(id) else {
            return (
                StatusCode::BAD_REQUEST,
                "invalid report id (expected 64 hex characters)",
            )
                .into_response();
        };
        Some(clean)
    } else {
        None
    };

    let mut filtered: Vec<ProverReportSummary> = load_report_summaries()
        .into_iter()
        .filter(|summary| {
            filter_report_summary(summary, &q, requested_id.as_deref(), ok_req, failed_req)
        })
        .collect();
    filtered.sort_by_key(|summary| summary.processed_ms);
    // latest=true overrides order/offset/limit: pick the last (max processed_ms)
    if q.latest.unwrap_or(false) {
        if let Some(last) = filtered.pop() {
            filtered = vec![last];
        } else {
            filtered.clear();
        }
    } else {
        // Apply ordering
        if matches!(q.order.as_deref(), Some("desc" | "DESC" | "Desc")) {
            filtered.reverse();
        }
        // Apply offset then limit
        if let Some(off) = q.offset {
            let off = off as usize;
            if off < filtered.len() {
                filtered = filtered.split_off(off);
            } else {
                filtered.clear();
            }
        }
        if let Some(lim) = q.limit {
            let cap = lim.min(1000) as usize; // safety cap
            if filtered.len() > cap {
                filtered.truncate(cap);
            }
        }
    }
    // If ids_only requested, project to ids only
    let s = if q.ids_only.unwrap_or(false) {
        let ids: Vec<String> = filtered.iter().map(|summary| summary.id.clone()).collect();
        norito::json::to_json_pretty(&ids).unwrap_or_else(|_| "[]".into())
    } else if q.messages_only.unwrap_or(false) {
        // Project to message summaries for failed reports only
        let msgs: Vec<norito::json::Value> = filtered
            .into_iter()
            .filter(|summary| !summary.ok)
            .map(|summary| {
                let mut m = norito::json::Map::new();
                m.insert("id".into(), norito::json::Value::from(summary.id));
                m.insert(
                    "error".into(),
                    summary
                        .error
                        .map(norito::json::Value::from)
                        .unwrap_or(norito::json::Value::Null),
                );
                norito::json::Value::Object(m)
            })
            .collect();
        norito::json::to_json_pretty(&msgs).unwrap_or_else(|_| "[]".into())
    } else {
        let reports: Vec<ProverReport> = filtered
            .into_iter()
            .filter_map(|summary| load_report(&summary.id))
            .collect();
        norito::json::to_json_pretty(&reports).unwrap_or_else(|_| "[]".into())
    };
    axum::response::Response::builder()
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(s))
        .unwrap()
}

#[cfg(all(feature = "app_api", any(test, feature = "ws_integration_tests")))]
/// GET /v1/zk/prover/reports/count — return number of matching prover reports.
pub async fn handle_count_reports(
    NoritoQuery(q): NoritoQuery<ProverListQuery>,
) -> impl IntoResponse {
    let ok_req = q.ok_only.unwrap_or(false);
    let failed_req = q.failed_only.unwrap_or(false) || q.errors_only.unwrap_or(false);
    if let Err(message) = validate_zk1_tag_filter(&q) {
        return (StatusCode::BAD_REQUEST, message).into_response();
    }
    let requested_id = if let Some(id) = q.id.as_deref() {
        let Some(clean) = sanitize_report_id(id) else {
            return (
                StatusCode::BAD_REQUEST,
                "invalid report id (expected 64 hex characters)",
            )
                .into_response();
        };
        Some(clean)
    } else {
        None
    };

    let count = load_report_summaries()
        .into_iter()
        .filter(|summary| {
            filter_report_summary(summary, &q, requested_id.as_deref(), ok_req, failed_req)
        })
        .count() as u64;
    let body = norito::json::to_json_pretty(&crate::json_object(vec![("count", count)]))
        .unwrap_or_else(|_| "{}".into());
    axum::response::Response::builder()
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body))
        .unwrap()
}

#[cfg(all(feature = "app_api", any(test, feature = "ws_integration_tests")))]
/// DELETE /v1/zk/prover/reports — bulk delete reports matching filters.
pub async fn handle_delete_reports(
    NoritoQuery(q): NoritoQuery<ProverListQuery>,
) -> impl IntoResponse {
    let ok_req = q.ok_only.unwrap_or(false);
    let failed_req = q.failed_only.unwrap_or(false) || q.errors_only.unwrap_or(false);
    if let Err(message) = validate_zk1_tag_filter(&q) {
        return (StatusCode::BAD_REQUEST, message).into_response();
    }
    let requested_id = if let Some(id) = q.id.as_deref() {
        let Some(clean) = sanitize_report_id(id) else {
            return (
                StatusCode::BAD_REQUEST,
                "invalid report id (expected 64 hex characters)",
            )
                .into_response();
        };
        Some(clean)
    } else {
        None
    };
    let matches: Vec<String> = load_report_summaries()
        .into_iter()
        .filter(|summary| {
            filter_report_summary(summary, &q, requested_id.as_deref(), ok_req, failed_req)
        })
        .map(|summary| summary.id)
        .collect();

    let mut deleted_ids = Vec::new();
    for id in matches {
        delete_report_files(&id);
        deleted_ids.push(id);
    }
    let deleted_count = deleted_ids.len() as u64;
    let body = norito::json::to_json_pretty(&crate::json_object(vec![
        crate::json_entry("deleted", deleted_count),
        crate::json_entry("ids", deleted_ids),
    ]))
    .unwrap_or_else(|_| "{}".into());
    axum::response::Response::builder()
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body))
        .unwrap()
}

#[cfg(all(feature = "app_api", any(test, feature = "ws_integration_tests")))]
/// GET /v1/zk/prover/reports/{id} — get a single report by id.
pub async fn handle_get_report(AxumPath(id): AxumPath<String>) -> impl IntoResponse {
    let Some(clean) = sanitize_report_id(&id) else {
        return (
            StatusCode::BAD_REQUEST,
            "invalid report id (expected 64 hex characters)",
        )
            .into_response();
    };
    load_report(&clean).map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |r| {
            let s = norito::json::to_json_pretty(&r).unwrap_or_else(|_| "{}".into());
            axum::response::Response::builder()
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(s))
                .unwrap()
        },
    )
}

#[cfg(all(feature = "app_api", any(test, feature = "ws_integration_tests")))]
/// DELETE /v1/zk/prover/reports/{id} — delete a single report by id.
pub async fn handle_delete_report(AxumPath(id): AxumPath<String>) -> impl IntoResponse {
    let Some(clean) = sanitize_report_id(&id) else {
        return (
            StatusCode::BAD_REQUEST,
            "invalid report id (expected 64 hex characters)",
        )
            .into_response();
    };
    let existed = report_path_from_sanitized(&clean).exists();
    delete_report_files(&clean);
    if existed {
        StatusCode::NO_CONTENT.into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

#[cfg(test)]
mod tests;
