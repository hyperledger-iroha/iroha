//! DA ingest and persistence tests.
use super::*;
use crate::da::taikai;
use crate::da::taikai::taikai_ingest;
use crate::da::taikai::taikai_ingest::{
    AnchorSendError, AnchorSender, collect_pending_uploads, process_batch,
};
use crate::da::taikai::{
    TAIKAI_ANCHOR_INVALID_SUFFIX, TAIKAI_ANCHOR_READY_PREFIX, TAIKAI_ANCHOR_READY_SUFFIX,
    TAIKAI_ANCHOR_REQUEST_PREFIX, TAIKAI_ANCHOR_REQUEST_SUFFIX, TAIKAI_ANCHOR_SENTINEL_PREFIX,
    TAIKAI_ANCHOR_SENTINEL_SUFFIX, TAIKAI_SPOOL_SUBDIR, TAIKAI_TRM_LINEAGE_PREFIX,
    TAIKAI_TRM_LINEAGE_SUFFIX, TAIKAI_TRM_LOCK_PREFIX, TAIKAI_TRM_LOCK_SUFFIX,
};
use crate::da::{
    DaReceiptLog, DaSpoolAction, DaSpoolActionOutput, DaSpoolBatch, DaSpooler, DaWorkLimit,
    ReplayCursorStore,
};
use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as BASE64;
use flate2::{Compression as FlateCompression, write::GzEncoder};
use http_body_util::BodyExt as _;
use iroha_config::parameters::actual::{
    DaTaikaiAnchor, LaneConfig as ConfigLaneConfig, Nexus as ConfigNexus, TelemetryProfile,
};
use iroha_core::{da::LaneEpoch, state::StateReadOnly, telemetry::Telemetry};
use iroha_crypto::{Algorithm, Hash, KeyPair, PrivateKey, Signature, SignatureOf};
use iroha_data_model::{
    account::AccountId,
    block::BlockHeader,
    da::{
        ingest::{DaIngestAdmissionLaneV1, DaIngestAdmissionPolicyV1, DaStripeLayout},
        types::{BlobDigest, DaRentQuote, StorageTicketId},
    },
    nexus::{DataSpaceCatalog, DataSpaceMetadata, LaneCatalog, LaneConfig as ModelLaneConfig},
    parameter::{Parameter, custom::CustomParameter},
    sorafs::pin_registry::ManifestDigest,
    taikai::{
        SegmentTimestamp, TAIKAI_ANCHOR_RECEIPT_SCHEMA_V1, TAIKAI_ANCHOR_RECEIPT_VERSION_V1,
        TaikaiAliasBinding, TaikaiAnchorReceiptBodyV1, TaikaiAnchorReceiptV1,
        TaikaiAvailabilityClass, TaikaiCarPointer, TaikaiCidIndexKey, TaikaiEnvelopeIndexes,
        TaikaiEventId, TaikaiRenditionId, TaikaiRenditionRouteV1, TaikaiRoutingManifestV1,
        TaikaiSegmentEnvelopeV1, TaikaiSegmentSigningBodyV1, TaikaiSegmentSigningManifestV1,
        TaikaiSegmentWindow, TaikaiStreamId, TaikaiTimeIndexKey,
    },
};
use iroha_model_base::name::Name;
use iroha_model_base::{topology::DataSpaceId, topology::LaneId};
use iroha_primitives::{json::Json, numeric::XorQuantity};
use iroha_telemetry::metrics::Metrics;
use iroha_test_samples::{ALICE_ID, BOB_ID};
use norito::{
    from_bytes,
    json::{self, Value},
    to_bytes,
};
use reqwest::Url;
use sorafs_car::{CarBuildPlan, PersistedChunkRecord};
use sorafs_manifest::{
    BLAKE3_256_MULTIHASH_CODE, ChunkingProfileV1,
    pdp::{PdpCommitmentV1, PdpMerkleTreeV1},
};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{ErrorKind, Write},
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    path::{Path, PathBuf},
    str::FromStr,
    sync::{
        Arc, Barrier, LazyLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use tempfile::tempdir;
use tokio::{fs as async_fs, sync::Mutex as AsyncMutex};
fn checked_signature(private_key: &PrivateKey, payload: &[u8]) -> Signature {
    Signature::try_new(private_key, payload).expect("test fixture signing should succeed")
}
fn checked_taikai_segment_signature(
    private_key: &PrivateKey,
    body: &TaikaiSegmentSigningBodyV1,
) -> SignatureOf<TaikaiSegmentSigningBodyV1> {
    SignatureOf::try_new(private_key, body).expect("test Taikai segment signing should succeed")
}
fn checked_fixture_keypair(seed: Vec<u8>, algorithm: Algorithm) -> KeyPair {
    KeyPair::try_from_seed(seed, algorithm).expect("test fixture key derivation should succeed")
}
fn checked_fixture_ed25519_keypair(seed: u8) -> KeyPair {
    checked_fixture_keypair(vec![seed; 32], Algorithm::Ed25519)
}
fn checked_random_keypair() -> KeyPair {
    KeyPair::try_random().expect("test fixture random key generation should succeed")
}
fn checked_random_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm)
        .expect("test fixture algorithm-specific random key generation should succeed")
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn da_ingest_compute_jobs_respect_configured_parallelism() {
    const LIMIT: usize = 2;
    let limiter = DaWorkLimit::new(LIMIT, 1);
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let (started_tx, started_rx) = mpsc::channel();
    let mut release_senders = Vec::with_capacity(LIMIT);
    let mut tasks = Vec::with_capacity(LIMIT);
    for id in 0..LIMIT {
        let (release_tx, release_rx) = mpsc::channel();
        release_senders.push(Some(release_tx));
        let limiter = limiter.clone();
        let active = Arc::clone(&active);
        let peak = Arc::clone(&peak);
        let started_tx = started_tx.clone();
        tasks.push(tokio::spawn(run_da_ingest_compute_job(
            Arc::new(limiter.enter(&ALICE_ID).unwrap()),
            Standing::Known,
            move || {
                let active_now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(active_now, Ordering::SeqCst);
                started_tx.send(id).expect("report started compute job");
                release_rx.recv().expect("release compute job");
                active.fetch_sub(1, Ordering::SeqCst);
                Ok::<_, (StatusCode, String)>(id)
            },
        )));
    }
    drop(started_tx);
    let first = started_rx
        .recv_timeout(crate::test_utils::HANG_LIMIT)
        .expect("first compute job should start");
    let second = started_rx
        .recv_timeout(crate::test_utils::HANG_LIMIT)
        .expect("second compute job should start");
    assert_ne!(first, second);
    assert_eq!(peak.load(Ordering::SeqCst), LIMIT);
    // One more request keeps its place. The next one finds the queue full.
    let queued_jobs = Arc::clone(&peak);
    let queued = tokio::spawn(run_da_ingest_compute_job(
        Arc::new(limiter.enter(&ALICE_ID).unwrap()),
        Standing::Known,
        move || Ok::<_, (StatusCode, String)>(queued_jobs.load(Ordering::SeqCst)),
    ));
    tokio::time::timeout(crate::test_utils::HANG_LIMIT, async {
        while limiter.waiting() != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the next request should wait for its turn");
    let rejected_job_ran = Arc::new(AtomicBool::new(false));
    let rejected_job_ran_in_worker = Arc::clone(&rejected_job_ran);
    let err = tokio::time::timeout(
        crate::test_utils::HANG_LIMIT,
        run_da_ingest_compute_job(
            Arc::new(limiter.enter(&BOB_ID).unwrap()),
            Standing::Known,
            move || {
                rejected_job_ran_in_worker.store(true, Ordering::SeqCst);
                Ok::<_, (StatusCode, String)>(())
            },
        ),
    )
    .await
    .expect("saturated compute admission must return promptly")
    .expect_err("saturated compute admission must fail fast");
    assert_eq!(err.0, StatusCode::SERVICE_UNAVAILABLE);
    assert!(err.1.contains("queue is full"));
    assert!(
        !rejected_job_ran.load(Ordering::SeqCst),
        "a rejected compute job must never reach a physical worker"
    );
    for sender in release_senders.into_iter().flatten() {
        let _ = sender.send(());
    }
    for task in tasks {
        task.await
            .expect("compute task should join")
            .expect("compute job should succeed");
    }
    assert_eq!(active.load(Ordering::SeqCst), 0);
    assert_eq!(peak.load(Ordering::SeqCst), LIMIT);
    assert_eq!(queued.await.unwrap().unwrap(), LIMIT);
    assert_eq!((limiter.waiting(), limiter.free()), (0, LIMIT));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_da_ingest_keeps_compute_permit_until_physical_worker_exits() {
    let limiter = DaWorkLimit::new(1, 0);
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let task = tokio::spawn(run_da_ingest_compute_job(
        Arc::new(limiter.enter(&ALICE_ID).unwrap()),
        Standing::Known,
        move || {
            started_tx.send(()).expect("report started compute job");
            release_rx.recv().expect("release physical compute job");
            Ok::<_, (StatusCode, String)>(())
        },
    ));
    started_rx
        .recv_timeout(crate::test_utils::HANG_LIMIT)
        .expect("physical compute job should start");
    task.abort();
    let join_error = task
        .await
        .expect_err("aborted request task should not complete normally");
    assert!(join_error.is_cancelled());
    assert_eq!(
        limiter.free(),
        0,
        "request cancellation must not release capacity while physical work continues"
    );
    assert_eq!(
        limiter.enter(&ALICE_ID).err().unwrap().0,
        StatusCode::TOO_MANY_REQUESTS,
        "the cancelled request still counts against its producer"
    );
    release_tx.send(()).expect("release physical compute job");
    tokio::time::timeout(crate::test_utils::HANG_LIMIT, async {
        while limiter.free() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("physical worker should release capacity");
    drop(
        limiter
            .enter(&ALICE_ID)
            .expect("the producer may start again"),
    );
}
#[tokio::test]
async fn restored_payload_and_producer_share_last_through_a_panicking_job() {
    let limiter = DaWorkLimit::new(1, 0);
    let restores = DaWorkLimit::new(1, 0);
    let mut place = limiter.enter(&ALICE_ID).unwrap();
    place.restored_payload = Some(restores.acquire(&ALICE_ID, Standing::Known).await.unwrap());
    let place = Arc::new(place);
    let error = run_da_ingest_compute_job(
        Arc::clone(&place),
        Standing::Known,
        || -> Result<(), (StatusCode, String)> { panic!("intentional DA worker panic") },
    )
    .await
    .unwrap_err();
    assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(limiter.free(), 1);
    assert_eq!(restores.free(), 0);
    assert_eq!(
        limiter.enter(&ALICE_ID).err().unwrap().0,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        run_da_ingest_compute_job(place, Standing::Begun, || Ok(7)).await,
        Ok(7)
    );
    assert_eq!(restores.free(), 1);
    drop(
        limiter
            .enter(&ALICE_ID)
            .expect("the producer may start again"),
    );
}
/// Start one request of `account`. Its task sends `label` when its turn comes, and then ends
/// the turn.
fn start_request(
    limiter: &DaWorkLimit,
    (account, standing): (&AccountId, Standing),
    label: &'static str,
    turns: &mpsc::Sender<&'static str>,
) -> tokio::task::JoinHandle<Result<(), StatusCode>> {
    let (queue, account, turns) = (limiter.clone(), account.clone(), turns.clone());
    tokio::spawn(async move {
        let _permit = queue
            .acquire(&account, standing)
            .await
            .map_err(|(status, _)| status)?;
        turns.send(label).expect("record the turn");
        Ok(())
    })
}
/// Start one request and wait until it holds its place.
async fn queue_request(
    limiter: &DaWorkLimit,
    sender: (&AccountId, Standing),
    label: &'static str,
    turns: &mpsc::Sender<&'static str>,
) -> tokio::task::JoinHandle<Result<(), StatusCode>> {
    let before = limiter.waiting();
    let task = start_request(limiter, sender, label, turns);
    tokio::time::timeout(crate::test_utils::HANG_LIMIT, async {
        while limiter.waiting() == before && !task.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the request should take a place");
    task
}
/// An account that repeats its fragments must not delay a live publisher behind all of them.
#[tokio::test]
async fn accounts_take_turns_in_the_ingest_queue() {
    let limiter = DaWorkLimit::new(1, 8);
    let running = limiter.acquire(&ALICE_ID, Standing::Known).await.unwrap();
    let (turns, order) = mpsc::channel();
    let mut tasks = Vec::new();
    for label in ["alice 1", "alice 2", "alice 3", "alice 4"] {
        tasks.push(queue_request(&limiter, (&ALICE_ID, Standing::Known), label, &turns).await);
    }
    for label in ["bob 1", "bob 2"] {
        tasks.push(queue_request(&limiter, (&BOB_ID, Standing::Known), label, &turns).await);
    }
    // A request that gave up keeps neither a place nor a turn.
    tasks[1].abort();
    assert!(tasks.remove(1).await.unwrap_err().is_cancelled());
    assert_eq!(limiter.waiting(), 5);
    drop(running);
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert_eq!(
        order.try_iter().collect::<Vec<_>>(),
        ["alice 1", "bob 1", "alice 3", "bob 2", "alice 4"]
    );
    assert_eq!((limiter.waiting(), limiter.free()), (0, 1));
}
#[tokio::test]
async fn a_full_ingest_queue_makes_room_for_an_account_with_fewer_requests() {
    let limiter = DaWorkLimit::new(1, 3);
    let running = limiter.acquire(&ALICE_ID, Standing::Known).await.unwrap();
    let (turns, order) = mpsc::channel();
    let mut tasks = Vec::new();
    for label in ["alice 1", "alice 2", "alice 3"] {
        tasks.push(queue_request(&limiter, (&ALICE_ID, Standing::Known), label, &turns).await);
    }
    let full = |result: Result<_, (StatusCode, String)>| result.err().unwrap().0;
    assert_eq!(
        full(limiter.acquire(&ALICE_ID, Standing::Known).await),
        StatusCode::SERVICE_UNAVAILABLE
    );
    // The first request of another account replaces the last one of the largest account.
    let (queue, first) = (limiter.clone(), turns.clone());
    let bob = tokio::spawn(async move {
        let _permit = queue.acquire(&BOB_ID, Standing::Known).await.unwrap();
        first.send("bob 1").unwrap();
    });
    assert_eq!(
        tasks.pop().unwrap().await.unwrap(),
        Err(StatusCode::SERVICE_UNAVAILABLE)
    );
    assert_eq!(limiter.waiting(), 3);
    // Two requests against one is a fair share, so nobody loses a place again.
    assert_eq!(
        full(limiter.acquire(&BOB_ID, Standing::Known).await),
        StatusCode::SERVICE_UNAVAILABLE
    );
    drop(running);
    bob.await.unwrap();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert_eq!(
        order.try_iter().collect::<Vec<_>>(),
        ["alice 1", "bob 1", "alice 2"]
    );
    assert_eq!((limiter.waiting(), limiter.free()), (0, 1));
}
/// Anyone with an account can name an opening. That must not cost a live publisher its place.
#[tokio::test]
async fn unknown_accounts_cannot_crowd_out_known_publishers() {
    let limiter = DaWorkLimit::new(1, 4);
    let running = limiter.acquire(&ALICE_ID, Standing::Known).await.unwrap();
    let (turns, order) = mpsc::channel();
    // Of accounts with equally many requests, the last one in this order loses its place first.
    let mut strangers: Vec<_> = (0..5)
        .map(|_| AccountId::new(KeyPair::random().public_key().clone()))
        .collect();
    strangers.sort();
    let late = strangers.pop().unwrap();
    let mut waiting = Vec::new();
    for (stranger, label) in strangers.iter().zip(["new 1", "new 2", "new 3", "new 4"]) {
        waiting.push(queue_request(&limiter, (stranger, Standing::New), label, &turns).await);
    }
    let refused = Err(StatusCode::SERVICE_UNAVAILABLE);
    let mut known = Vec::new();
    for (account, label) in [
        (&*ALICE_ID, "alice 1"),
        (&*ALICE_ID, "alice 2"),
        (&*BOB_ID, "bob 1"),
    ] {
        known.push(start_request(
            &limiter,
            (account, Standing::Known),
            label,
            &turns,
        ));
        assert_eq!(waiting.pop().unwrap().await.unwrap(), refused);
        assert_eq!(limiter.waiting(), 4);
    }
    // Known publishers leave the last of these four places to whoever has it.
    for sender in [(&*BOB_ID, Standing::Known), (&late, Standing::New)] {
        let task = start_request(&limiter, sender, "never", &turns);
        assert_eq!(task.await.unwrap(), refused);
    }
    drop(running);
    for task in known.into_iter().chain(waiting) {
        task.await.unwrap().unwrap();
    }
    assert_eq!(
        order.try_iter().collect::<Vec<_>>(),
        ["alice 1", "new 1", "bob 1", "alice 2"]
    );
    assert_eq!((limiter.waiting(), limiter.free()), (0, 1));
}
#[tokio::test]
async fn a_full_ingest_queue_refuses_no_request_that_has_begun() {
    let limiter = DaWorkLimit::new(1, 4);
    let running = limiter.acquire(&BOB_ID, Standing::Known).await.unwrap();
    let (turns, order) = mpsc::channel();
    let mut tasks = Vec::new();
    for (sender, label) in [
        ((&*ALICE_ID, Standing::Begun), "alice 1"),
        ((&*ALICE_ID, Standing::Begun), "alice 2"),
        ((&*BOB_ID, Standing::Begun), "bob 1"),
        ((&*BOB_ID, Standing::Known), "never"),
    ] {
        tasks.push(queue_request(&limiter, sender, label, &turns).await);
    }
    let refused = Err(StatusCode::SERVICE_UNAVAILABLE);
    let [stranger, other] =
        [(); 2].map(|()| AccountId::new(KeyPair::random().public_key().clone()));
    let new = start_request(&limiter, (&stranger, Standing::New), "never", &turns);
    assert_eq!(tasks.pop().unwrap().await.unwrap(), refused);
    // Only the new request has not begun yet, and its line may keep one place.
    let known = start_request(&limiter, (&other, Standing::Known), "never", &turns);
    assert_eq!(known.await.unwrap(), refused);
    // A request that comes back for its next job needs that place more.
    tasks.push(start_request(
        &limiter,
        (&BOB_ID, Standing::Begun),
        "bob 2",
        &turns,
    ));
    assert_eq!(new.await.unwrap(), refused);
    drop(running);
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert_eq!(
        order.try_iter().collect::<Vec<_>>(),
        ["alice 1", "bob 1", "alice 2", "bob 2"]
    );
    assert_eq!((limiter.waiting(), limiter.free()), (0, 1));
}
/// The payload of a request that had a turn is already verified. Refuse a later one instead.
#[tokio::test]
async fn a_begun_request_goes_first_and_keeps_its_place() {
    let limiter = DaWorkLimit::new(1, 3);
    let running = limiter.acquire(&BOB_ID, Standing::Known).await.unwrap();
    let (turns, order) = mpsc::channel();
    let mut tasks = Vec::new();
    for (standing, label) in [
        (Standing::Known, "second"),
        (Standing::Begun, "begun"),
        (Standing::Known, "third"),
    ] {
        tasks.push(queue_request(&limiter, (&ALICE_ID, standing), label, &turns).await);
    }
    let bob = start_request(&limiter, (&BOB_ID, Standing::Known), "bob", &turns);
    assert_eq!(
        tasks.pop().unwrap().await.unwrap(),
        Err(StatusCode::SERVICE_UNAVAILABLE)
    );
    drop(running);
    tasks.push(bob);
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert_eq!(
        order.try_iter().collect::<Vec<_>>(),
        ["begun", "bob", "second"]
    );
    assert_eq!((limiter.waiting(), limiter.free()), (0, 1));
}
#[test]
fn one_publisher_leaves_a_quarter_of_the_ingest_queue_to_the_others() {
    let limiter = DaWorkLimit::new(1, 7);
    let places: Vec<_> = (0..6)
        .map(|_| limiter.enter(&ALICE_ID).expect("share of one publisher"))
        .collect();
    let refused = limiter.clone().enter(&ALICE_ID).err().unwrap();
    assert_eq!(refused.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(
        refused.1.contains("6 DA requests in progress"),
        "{}",
        refused.1
    );
    drop(limiter.enter(&BOB_ID).expect("another publisher"));
    drop(places);
    drop(limiter.enter(&ALICE_ID).expect("a finished request"));
    // Even the smallest queue serves a publisher.
    drop(DaWorkLimit::new(1, 0).enter(&ALICE_ID).unwrap());
}
#[test]
fn a_publisher_cannot_extend_its_retention_with_a_later_issuance() {
    let now = 1_800_000_000;
    for issued in [1, now, now + 300] {
        require_current_issuance(issued, now).expect("a plausible clock");
    }
    let (status, reason) = require_current_issuance(now + 301, now).unwrap_err();
    // The publisher may send the same signed bytes again once this is true.
    assert_eq!(status, StatusCode::TOO_EARLY);
    assert!(reason.contains("301 s in the future"), "{reason}");
    assert!(require_current_issuance(u64::MAX, now).is_err());
}

#[test]
fn checked_fixture_ed25519_keypair_uses_fallible_seed_derivation() {
    assert_eq!(
        checked_fixture_ed25519_keypair(0x50).algorithm(),
        Algorithm::Ed25519
    );
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
    );
}
#[test]
fn replay_cursor_temp_path_keeps_suffixes() {
    let base = Path::new("/var/lib/iroha/replay_cursors.norito.json");
    let tmp = persistence::replay_cursor_temp_path(base);
    assert_eq!(
        tmp,
        Path::new("/var/lib/iroha/replay_cursors.norito.json.tmp")
    );
}
#[path = "tests/error_response_tests.rs"]
mod error_response_tests;
#[test]
fn parse_storage_ticket_hex_validates_variants() {
    let valid = format!("0x{}", "aa".repeat(32));
    let parsed = parse_storage_ticket_hex(&valid).expect("valid ticket");
    assert_eq!(parsed.len(), 32);
    assert!(parse_storage_ticket_hex("").is_err());
    assert!(parse_storage_ticket_hex("zz").is_err());
    assert!(parse_storage_ticket_hex("ab").is_err(), "too short");
}
fn spool_artifact_path(
    spool_dir: &Path,
    prefix: &str,
    ticket: &StorageTicketId,
    sequence: u64,
    fingerprint: [u8; 32],
) -> PathBuf {
    spool_artifact_path_for_key(
        spool_dir,
        prefix,
        LaneId::new(1),
        1,
        sequence,
        ticket,
        fingerprint,
    )
}
fn spool_artifact_path_for_key(
    spool_dir: &Path,
    prefix: &str,
    lane_id: LaneId,
    epoch: u64,
    sequence: u64,
    ticket: &StorageTicketId,
    fingerprint: [u8; 32],
) -> PathBuf {
    match prefix {
        "manifest-" | "pdp-commitment-" => {
            let file_name = if prefix == "manifest-" {
                "manifest.norito"
            } else {
                "pdp-commitment.norito"
            };
            let artifact_dir = persistence::ticket_artifact_dir(spool_dir, ticket);
            fs::create_dir_all(&artifact_dir).expect("create ticket artifact fixture directory");
            artifact_dir.join(file_name)
        }
        "da-commitment-" | "da-commitment-schedule-" | "da-pin-intent-" | "da-pin-scope-" => {
            let lane = lane_id.as_u32();
            let ticket_hex = hex::encode(ticket.as_bytes());
            let fingerprint_hex = hex::encode(fingerprint);
            spool_dir.join(format!(
                "{prefix}{lane:08x}-{epoch:016x}-{sequence:016x}-{ticket_hex}-{fingerprint_hex}.norito"
            ))
        }
        other => panic!("unknown spool artifact prefix `{other}`"),
    }
}
fn source_budget(bytes: u64) -> crate::da::source::Budget<'static> {
    crate::da::source::Budget {
        total: bytes,
        stream: bytes,
        account_streams: &[],
    }
}
#[test]
fn source_budget_survives_restart_keeps_busy_custody_and_reclaims_partial_expiry() {
    for class in [BlobClass::NexusLaneSidecar, BlobClass::TaikaiSegment] {
        check_source_expiry(class);
    }
}
fn check_source_expiry(class: BlobClass) {
    use iroha_data_model::da::manifest::DaManifestV1;
    let temp = tempdir().unwrap();
    let spool = temp.path().canonicalize().unwrap();
    let context = sample_manifest_context_for(class);
    let canonical = normalize_payload(&context.request).unwrap();
    let store = build_chunk_store(&context.request, canonical.as_slice());
    let mut first = context.artifacts.manifest.clone();
    first.issued_at_unix = 10;
    first.retention_policy.hot_retention_secs = 3;
    first.retention_policy.cold_retention_secs = 10;
    if class == BlobClass::TaikaiSegment {
        first.metadata.items.push(sample_stream_transaction());
    }
    let mut second = first.clone();
    second.storage_ticket = StorageTicketId::new([0x65; 32]);
    second.issued_at_unix = 22;
    let digest = |m: &DaManifestV1| *blake3::hash(&norito::to_bytes(m).unwrap()).as_bytes();
    let extents: Vec<_> = first
        .chunks
        .iter()
        .map(|c| (u64::from(c.length).div_ceil(4096) + 1) * 4096)
        .collect();
    let media = class == BlobClass::TaikaiSegment;
    let sidecars: usize = context
        .request
        .metadata
        .items
        .iter()
        .map(|item| item.key.len() + item.value.len())
        .sum();
    let evidence = if media {
        (16 + (3 * (first.chunks.len() * 96 + 2 * sidecars) as u64).div_ceil(4096)) * 4096
    } else {
        0
    };
    let one = 3 * 4096 + evidence + extents.iter().sum::<u64>();
    // The node also needs room for the shard that is being written.
    let staged = *extents.iter().max().unwrap();
    let admissions = std::cell::Cell::new(0);
    let retain = |manifest: &DaManifestV1, assigned, finalized, budget: u64| {
        let mut request = context.request.clone();
        request.sequence += u64::from(manifest.storage_ticket != first.storage_ticket);
        // The budget of the stream limits paid media, and that of the node other sources.
        let mut limits = source_budget(budget);
        limits.total = if media { budget * 2 } else { budget } + staged;
        crate::da::source::retain(
            &spool,
            &request,
            &store,
            canonical.as_slice(),
            (manifest, &digest(manifest)),
            (assigned, finalized, limits),
            || {
                admissions.set(admissions.get() + 1);
                Ok(())
            },
        )
    };
    assert_eq!(
        retain(&first, 12, 10, one - 1).unwrap_err().0,
        StatusCode::INSUFFICIENT_STORAGE
    );
    assert_eq!(
        admissions.get(),
        0,
        "a full spool must not freeze the assignment"
    );
    let conflict = crate::da::source::retain(
        &spool,
        &context.request,
        &store,
        canonical.as_slice(),
        (&second, &digest(&second)),
        (22, 10, source_budget(4 * one)),
        || {
            Err(std::io::Error::new(
                ErrorKind::AlreadyExists,
                "another assignment won",
            ))
        },
    )
    .unwrap_err();
    assert_eq!(conflict.0, StatusCode::CONFLICT);
    assert!(
        !persistence::ticket_artifact_dir(&spool, &first.storage_ticket)
            .join("source")
            .exists()
    );
    let writer = retain(&first, 12, 10, one).unwrap();
    assert_eq!(
        admissions.get(),
        1,
        "a failed assignment must not consume capacity"
    );
    let confirmations =
        iroha_fs::PrivateDirectory::open_or_create(spool.join("taikai-published")).unwrap();
    let confirmation = hex::encode(first.storage_ticket.as_bytes());
    confirmations
        .write_atomic(&confirmation, &[7; 32], iroha_fs::PublishMode::CreateNew)
        .unwrap();
    let ticket_dir = persistence::ticket_artifact_dir(&spool, &first.storage_ticket);
    fs::write(ticket_dir.join("unrelated"), b"preserved receipt metadata").unwrap();
    // The original server assignment extends an older supplied manifest only once.
    assert!(writer.require_live(21).is_ok());
    assert!(writer.require_live(22).is_err());
    assert_eq!(
        retain(&second, 22, 22, one).unwrap_err().0,
        StatusCode::INSUFFICIENT_STORAGE
    );
    drop(writer);
    let stage = iroha_fs::PrivateDirectory::open(
        spool
            .join("source-quota")
            .join(format!("stripe-{:02x}", first.storage_ticket.as_bytes()[0])),
    )
    .unwrap();
    let interrupted = ".iroha-fs-1234-77.tmp";
    stage
        .write_atomic(
            interrupted,
            b"interrupted unpublished shard",
            iroha_fs::PublishMode::CreateNew,
        )
        .unwrap();
    // Every invocation opens the durable journal afresh; an identical retry carries no new charge.
    drop(retain(&first, 12, 21, one - 1).unwrap());
    assert!(stage.read_optional(interrupted, 64).unwrap().is_none());
    assert!(retain(&first, 19, 21, one).is_err());
    assert_eq!(
        retain(&second, 22, 21, one).unwrap_err().0,
        StatusCode::INSUFFICIENT_STORAGE
    );
    assert!(crate::da::source::verify_completion(&spool, &first, &digest(&first), 19).is_err());
    let reader = crate::da::source::verify_completion(&spool, &first, &digest(&first), 12).unwrap();
    assert_eq!(
        retain(&second, 22, 22, one).unwrap_err().0,
        StatusCode::INSUFFICIENT_STORAGE
    );
    reader.revalidate().unwrap();
    assert!(
        confirmations
            .read_optional(&confirmation, 32)
            .unwrap()
            .is_some()
    );
    drop(reader);
    // An interrupted expiry may leave an original reservation and only some shard files.
    fs::remove_file(ticket_dir.join("source/manifest.blake3")).unwrap();
    fs::remove_file(ticket_dir.join("source/chunk_00000.bin")).unwrap();
    if media {
        // The shards are gone. The signed evidence is still on disk and charged.
        assert_eq!(
            retain(&second, 22, 22, one + evidence - 1).unwrap_err().0,
            StatusCode::INSUFFICIENT_STORAGE
        );
        assert!(!ticket_dir.join("source").exists());
    }
    drop(retain(&second, 22, 22, one + evidence).unwrap());
    assert_eq!(
        confirmations
            .read_optional(&confirmation, 32)
            .unwrap()
            .is_none(),
        media
    );
    assert!(!ticket_dir.join("source").exists());
    assert_eq!(
        fs::read(ticket_dir.join("unrelated")).unwrap(),
        b"preserved receipt metadata"
    );
    assert!(crate::da::source::verify_completion(&spool, &second, &digest(&second), 22).is_ok());
    for stale_or_current in [10, 22] {
        // The next try of a paid request gets a new assignment and a new deadline.
        assert_eq!(
            retain(&first, 12, stale_or_current, one).unwrap_err().0,
            if media {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::CONFLICT
            }
        );
    }
}

#[test]
fn ordinary_producer_shares_survive_retries_and_release_on_expiry() {
    use crate::da::source;
    let temp = tempdir().unwrap();
    let spool = temp.path().canonicalize().unwrap();
    let context = sample_manifest_context_for(BlobClass::NexusLaneSidecar);
    let canonical = normalize_payload(&context.request).unwrap();
    let store = build_chunk_store(&context.request, canonical.as_slice());
    let retain = |owner: &AccountId, ticket: u8, budget| {
        let mut request = context.request.clone();
        request.owner = owner.clone();
        let mut manifest = context.artifacts.manifest.clone();
        manifest.issued_at_unix = 10;
        manifest.retention_policy.hot_retention_secs = 10;
        manifest.retention_policy.cold_retention_secs = 10;
        manifest.storage_ticket = StorageTicketId::new([ticket; 32]);
        source::retain(
            &spool,
            &request,
            &store,
            canonical.as_slice(),
            (&manifest, &[ticket; 32]),
            (10, 0, source_budget(budget)),
            || Ok(()),
        )
        .map(drop)
    };
    retain(&ALICE_ID, 1, u64::MAX).unwrap();
    let (charge, _) = source::usage(&spool).unwrap();
    let budget = charge * 3;
    retain(&ALICE_ID, 1, budget).expect("an identical retry adds no charge");
    assert_eq!(
        retain(&BOB_ID, 1, budget).unwrap_err().0,
        StatusCode::CONFLICT
    );
    let (status, message) = retain(&ALICE_ID, 2, 8 * charge / 3 - 1).unwrap_err();
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE);
    assert!(message.contains("producer holds its share"), "{message}");
    retain(&ALICE_ID, 2, (8 * charge).div_ceil(3)).unwrap();
    retain(&BOB_ID, 3, 4 * charge).expect("another producer has room");
    assert_eq!(source::usage(&spool).unwrap(), (3 * charge, 0));
    assert_eq!(source::retire_expired(&spool, 20, 64).unwrap(), (3, 0));
    assert_eq!(source::usage(&spool).unwrap(), (0, 0));
    assert_eq!(
        fs::read_dir(spool.join("source-quota/producers"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn a_paid_ticket_keeps_its_sequence_and_paid_streams_leave_room_for_other_data() {
    use crate::da::source::{self, Budget, Kept};
    let temp = tempdir().unwrap();
    let spool = temp.path().canonicalize().unwrap();
    let context = sample_manifest_context_for(BlobClass::TaikaiSegment);
    let canonical = normalize_payload(&context.request).unwrap();
    let store = build_chunk_store(&context.request, canonical.as_slice());
    let mut first = context.artifacts.manifest.clone();
    first.issued_at_unix = 10;
    first.retention_policy.hot_retention_secs = 10;
    first.retention_policy.cold_retention_secs = 10;
    first.metadata.items.push(sample_stream_transaction());
    let mut other = first.clone();
    other.storage_ticket = StorageTicketId::new([0x65; 32]);
    let ample = source_budget(1 << 40);
    let retain =
        |manifest: &iroha_data_model::da::manifest::DaManifestV1, sequence, assigned, budget| {
            let mut request = context.request.clone();
            request.sequence = sequence;
            source::retain(
                &spool,
                &request,
                &store,
                canonical.as_slice(),
                (manifest, &[7; 32]),
                (assigned, 0, budget),
                || Ok(()),
            )
            .map(drop)
        };
    // One stream may use everything that paid streams share, and no more.
    let full = retain(
        &first,
        0,
        10,
        Budget {
            total: 4 * 4096,
            ..ample
        },
    )
    .unwrap_err();
    assert_eq!(full.0, StatusCode::INSUFFICIENT_STORAGE);
    retain(&first, 0, 10, ample).unwrap();
    let charge: u64 = {
        let full = retain(&other, 1, 10, Budget { stream: 1, ..ample }).unwrap_err();
        let used = full.1.split("this stream: ").nth(1).unwrap();
        used.split(' ').next().unwrap().parse().unwrap()
    };
    let shared = |total| retain(&other, 1, 10, Budget { total, ..ample });
    let refused = shared(charge * 8 / 3 - 4).unwrap_err();
    assert_eq!(refused.0, StatusCode::INSUFFICIENT_STORAGE);
    assert!(refused.1.contains("all paid streams"), "{}", refused.1);

    // The same signed segment at another sequence would share the files of the first one.
    for assigned in [10, 10_000] {
        let conflict = retain(&first, 1, assigned, ample).unwrap_err();
        assert_eq!(conflict.0, StatusCode::CONFLICT, "{}", conflict.1);
    }
    // An interrupted expiry can leave the reservation without its shards. Its next step
    // must not find the shards of another reservation.
    let directory = persistence::ticket_artifact_dir(&spool, &first.storage_ticket);
    fs::remove_dir_all(directory.join("source")).unwrap();
    let conflict = retain(&first, 1, 10_000, ample).unwrap_err();
    assert_eq!(conflict.0, StatusCode::CONFLICT, "{}", conflict.1);

    let kept = |finalized| source::kept(&spool, &first, 10, finalized).unwrap();
    assert_eq!((kept(19), kept(20)), (Kept::Live, Kept::Leaving));
    assert_eq!(source::retire_expired(&spool, 20, 64).unwrap(), (1, 0));
    assert_eq!(kept(20), Kept::Leaving);
    let conflict = retain(&first, 1, 10_000, ample).unwrap_err();
    assert_eq!(conflict.0, StatusCode::CONFLICT, "{}", conflict.1);
    // The sequence stays busy until the evidence of the first ticket is gone. That is also
    // the answer to the same request, because its publisher can send it again.
    for manifest in [&other, &first] {
        let busy = retain(manifest, 0, 10_000, ample).unwrap_err();
        assert_eq!(busy.0, StatusCode::SERVICE_UNAVAILABLE, "{}", busy.1);
    }
    let [stream] = source::streams_with_evidence(&spool).unwrap()[..] else {
        panic!("one stream has evidence");
    };
    let rows = |from| source::expired_fragments(&spool, &stream, from).unwrap();
    assert_eq!((rows(0).len(), rows(1).len()), (1, 0));
    source::forget(&spool, rows(0).map(Result::unwrap).collect()).unwrap();
    assert!(source::streams_with_evidence(&spool).unwrap().is_empty());
    assert_eq!(kept(20), Kept::Nothing);
    // The process may stop before it removes the empty directory.
    iroha_fs::PrivateDirectory::open(spool.join("source-quota/evidence"))
        .and_then(|evidence| evidence.ensure_child(hex::encode(stream)))
        .unwrap();
    source::settle(&spool).unwrap();
    assert!(source::streams_with_evidence(&spool).unwrap().is_empty());
    retain(&other, 0, 10_000, ample).unwrap();
    assert_eq!(source::usage(&spool).unwrap(), (charge, charge));
    // Both charges of the first ticket were returned.
    let full = retain(
        &first,
        1,
        10_000,
        Budget {
            stream: charge * 2 - 1,
            ..ample
        },
    )
    .unwrap_err();
    assert!(
        full.1.contains(&format!("this stream: {charge} of")),
        "{}",
        full.1
    );
}

/// Retain one fragment of the paid stream `stream` from second 10 until `expires`.
fn retain_paid(
    spool: &Path,
    stream: u8,
    expires: u64,
    budget: crate::da::source::Budget<'_>,
) -> Result<(), (StatusCode, String)> {
    let context = sample_manifest_context_for(BlobClass::TaikaiSegment);
    let canonical = normalize_payload(&context.request).unwrap();
    let store = build_chunk_store(&context.request, canonical.as_slice());
    let mut manifest = context.artifacts.manifest.clone();
    manifest.storage_ticket = StorageTicketId::new([stream; 32]);
    manifest.issued_at_unix = 10;
    manifest.retention_policy.hot_retention_secs = expires - 10;
    manifest.retention_policy.cold_retention_secs = expires - 10;
    manifest.metadata.items.push(MetadataEntry::new(
        "taikai.stream_transaction",
        hex::encode([stream; 32]).into_bytes(),
        MetadataVisibility::Public,
    ));
    crate::da::source::retain(
        spool,
        &context.request,
        &store,
        canonical.as_slice(),
        (&manifest, &[7; 32]),
        (10, 0, budget),
        || Ok(()),
    )
    .map(drop)
}

#[test]
fn one_account_leaves_paid_storage_to_the_others() {
    use crate::da::source::{self, Budget};
    let temp = tempdir().unwrap();
    let spool = temp.path().canonicalize().unwrap();
    retain_paid(&spool, 1, 20, source_budget(1 << 40)).unwrap();
    let (_, charge) = source::usage(&spool).unwrap();
    // Paid streams share four and a half fragments, so one account gets two of them.
    let budget = |account_streams| Budget {
        total: 6 * charge,
        stream: charge,
        account_streams,
    };
    retain_paid(&spool, 2, 1000, budget(&[[1; 32], [3; 32]])).unwrap();
    let third = || retain_paid(&spool, 3, 1000, budget(&[[1; 32], [2; 32]]));
    let (status, message) = third().unwrap_err();
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE);
    let used = format!("the streams of this account: {} of", 2 * charge);
    assert!(message.contains(&used), "{message}");
    // Another account still has its own share.
    retain_paid(&spool, 4, 1000, budget(&[])).unwrap();
    // The first account goes on once its oldest fragment and the evidence of it are gone.
    assert_eq!(source::retire_expired(&spool, 20, 64).unwrap(), (1, 0));
    let expired = source::expired_fragments(&spool, &[1; 32], 0).unwrap();
    source::forget(&spool, expired.map(Result::unwrap).collect()).unwrap();
    retain_paid(&spool, 3, 1000, budget(&[[1; 32], [2; 32]])).unwrap();
}

/// Weeks of ordinary data lie in thousands of later spans. Opening each of them for every new
/// fragment would hold up all admissions of the node.
#[test]
fn a_new_fragment_does_not_look_at_later_deadlines() {
    let temp = tempdir().unwrap();
    let spool = temp.path().canonicalize().unwrap();
    let budget = source_budget(1 << 40);
    retain_paid(&spool, 1, 1000, budget).unwrap();
    // A file cannot be opened as a span, so a look at it fails the admission.
    let span = |deadline: u64| {
        let live = spool.join("source-quota/live");
        live.join(format!("{:016x}", deadline / 256))
    };
    fs::write(span(5000), b"").unwrap();
    retain_paid(&spool, 2, 2000, budget).unwrap();
    fs::write(span(300), b"").unwrap();
    assert!(retain_paid(&spool, 3, 2000, budget).is_err());
}

#[test]
fn missing_source_journal_cannot_reset_an_occupied_spool_budget() {
    let temp = tempdir().unwrap();
    let spool = temp.path().canonicalize().unwrap();
    let context = sample_manifest_context_for(BlobClass::NexusLaneSidecar);
    let canonical = normalize_payload(&context.request).unwrap();
    let store = build_chunk_store(&context.request, canonical.as_slice());
    let manifest = &context.artifacts.manifest;
    let retain = || {
        crate::da::source::retain(
            &spool,
            &context.request,
            &store,
            canonical.as_slice(),
            (manifest, context.artifacts.manifest_hash.as_bytes()),
            (0, 0, source_budget(1 << 30)),
            || Ok(()),
        )
    };
    drop(retain().unwrap());
    fs::rename(
        spool.join("source-quota"),
        spool.join("missing-source-quota"),
    )
    .unwrap();
    assert!(retain().is_err());
    assert!(!spool.join("source-quota/totals.norito").exists());
    assert!(
        persistence::ticket_artifact_dir(&spool, &manifest.storage_ticket)
            .join("source/manifest.blake3")
            .is_file()
    );
}

#[test]
fn retained_da_source_contains_every_committed_shard_and_refuses_replacement() {
    let temp = tempdir().expect("temporary spool");
    let spool = temp.path().canonicalize().expect("absolute spool");
    let context = sample_manifest_context_for(BlobClass::NexusLaneSidecar);
    let canonical = normalize_payload(&context.request).expect("canonical payload");
    let store = build_chunk_store(&context.request, canonical.as_slice());
    let manifest = &context.artifacts.manifest;
    let retain = || {
        crate::da::source::retain(
            &spool,
            &context.request,
            &store,
            canonical.as_slice(),
            (manifest, context.artifacts.manifest_hash.as_bytes()),
            (0, 0, source_budget(u64::MAX)),
            || Ok(()),
        )
    };
    retain().expect("initial source publication");
    retain().expect("identical retry");
    let directory =
        persistence::ticket_artifact_dir(&spool, &manifest.storage_ticket).join("source");
    assert_eq!(
        fs::read(directory.join("manifest.blake3"))
            .unwrap()
            .as_slice(),
        context.artifacts.manifest_hash.as_bytes()
    );
    assert!(manifest.chunks.iter().any(|chunk| chunk.parity));
    for chunk in &manifest.chunks {
        let bytes = fs::read(directory.join(format!("chunk_{:05}.bin", chunk.index))).unwrap();
        assert_eq!(bytes.len(), chunk.length as usize);
        assert_eq!(blake3::hash(&bytes).as_bytes(), chunk.commitment.as_bytes());
    }
    let verify = || {
        crate::da::source::verify_completion(
            &spool,
            manifest,
            context.artifacts.manifest_hash.as_bytes(),
            0,
        )
    };
    verify().unwrap();
    assert!(crate::da::source::verify_completion(&spool, manifest, &[0; 32], 0).is_err());
    let parity = manifest.chunks.iter().find(|chunk| chunk.parity).unwrap();
    let path = directory.join(format!("chunk_{:05}.bin", parity.index));
    let original = fs::read(&path).unwrap();
    let verified = verify().unwrap();
    fs::remove_file(&path).unwrap();
    assert!(verified.revalidate().is_err());
    drop(verified);
    assert!(
        verify().is_err(),
        "marker cannot stand in for missing parity"
    );
    retain().expect("identical prepare can repair a missing file");
    fs::write(&path, &original[..original.len() - 1]).unwrap();
    assert!(verify().is_err(), "truncated parity must reject");
    fs::write(&path, &original).unwrap();
    verify().unwrap();
    let first = directory.join("chunk_00000.bin");
    let changed = vec![0xDB; manifest.chunks[0].length as usize];
    fs::write(&first, &changed).unwrap();
    assert!(verify().is_err(), "equal-length corrupt data must reject");
    assert!(retain().is_err());
    assert_eq!(fs::read(first).unwrap(), changed);
}

fn write_sample_manifest_artifact(
    dir: &Path,
) -> (
    ManifestFixtureContext,
    persistence::LoadedManifestArtifact,
    BlobDigest,
) {
    let context = sample_manifest_context_for(BlobClass::NexusLaneSidecar);
    let ticket = context.artifacts.storage_ticket;
    let path = spool_artifact_path_for_key(
        dir,
        "manifest-",
        context.request.lane_id,
        context.request.epoch,
        context.request.sequence,
        &ticket,
        *context.artifacts.fingerprint.as_bytes(),
    );
    fs::write(&path, &context.artifacts.encoded).expect("manifest artifact");
    let artifact =
        persistence::load_manifest_artifact_from_spool(dir, &ticket).expect("manifest artifact");
    let manifest_hash = BlobDigest::from_hash(blake3_hash(&artifact.bytes));
    (context, artifact, manifest_hash)
}
#[tokio::test]
async fn da_spooler_executes_batch_before_ack() {
    let marker = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let spooler = DaSpooler::spawn(
        NonZeroUsize::new(4).expect("non-zero queue"),
        NonZeroUsize::new(2).expect("non-zero batch"),
        crate::routing::MaybeTelemetry::disabled(),
    );
    let mut batch = DaSpoolBatch::new();
    let marker_for_action = Arc::clone(&marker);
    batch.push(DaSpoolAction::new("test_artifact", move || {
        marker_for_action.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(DaSpoolActionOutput::None)
    }));
    let report = spooler.submit(batch).await;
    assert_eq!(marker.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(report.actions().len(), 1);
    assert_eq!(report.actions()[0].kind(), "test_artifact");
    assert!(report.actions()[0].error().is_none());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn da_spooler_cancelled_pending_send_restores_queue_depth() {
    let spooler = DaSpooler::spawn(
        NonZeroUsize::new(1).expect("non-zero queue"),
        NonZeroUsize::new(1).expect("non-zero batch"),
        crate::routing::MaybeTelemetry::disabled(),
    );
    // Dropping the runtime waits for every blocking-pool thread. The blocked action therefore
    // also returns when `release_tx` is dropped, so a failed assertion below is reported
    // instead of parking the test forever.
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let bound = crate::test_utils::HANG_LIMIT;
    let mut first_batch = DaSpoolBatch::new();
    first_batch.push(DaSpoolAction::new("blocked", move || {
        let _ = started_tx.send(());
        let _ = release_rx.recv();
        Ok(DaSpoolActionOutput::None)
    }));
    let first_spooler = Arc::clone(&spooler);
    let first = tokio::spawn(async move { first_spooler.submit(first_batch).await });
    tokio::time::timeout(bound, started_rx)
        .await
        .expect("first worker action must start")
        .expect("first worker action started");

    let mut second_batch = DaSpoolBatch::new();
    second_batch.push(DaSpoolAction::new("queued", || {
        Ok(DaSpoolActionOutput::None)
    }));
    let second_spooler = Arc::clone(&spooler);
    let second = tokio::spawn(async move { second_spooler.submit(second_batch).await });
    tokio::time::timeout(bound, async {
        // A batch counts itself before it takes a slot, so wait for the slot as well.
        while spooler.queued_depth() != 1 || !spooler.queue_is_full() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("second batch must fill the bounded queue");

    let mut third_batch = DaSpoolBatch::new();
    third_batch.push(DaSpoolAction::new("cancelled", || {
        Ok(DaSpoolActionOutput::None)
    }));
    let third_spooler = Arc::clone(&spooler);
    let third = tokio::spawn(async move { third_spooler.submit(third_batch).await });
    tokio::time::timeout(bound, async {
        while spooler.queued_depth() != 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("third submit must wait behind the full queue");
    third.abort();
    assert!(
        third
            .await
            .expect_err("third submit must cancel")
            .is_cancelled()
    );
    assert_eq!(
        spooler.queued_depth(),
        1,
        "cancelling a pending send must release its reserved depth"
    );

    release_tx.send(()).expect("release the blocked action");
    tokio::time::timeout(bound, first)
        .await
        .expect("first submit must finish")
        .expect("first submit task");
    tokio::time::timeout(bound, second)
        .await
        .expect("second submit must finish")
        .expect("second submit task");
    assert_eq!(spooler.queued_depth(), 0);
}
#[test]
fn da_spool_batch_reports_action_panic_as_error() {
    let marker = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut batch = DaSpoolBatch::new();
    batch.push(DaSpoolAction::new(
        "manifest",
        || -> Result<DaSpoolActionOutput, String> {
            panic!("panic during DA spool action");
        },
    ));
    let marker_for_action = Arc::clone(&marker);
    batch.push(DaSpoolAction::new("receipt_log", move || {
        marker_for_action.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(DaSpoolActionOutput::None)
    }));
    let report = batch.execute_sync();
    assert_eq!(marker.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(report.actions().len(), 2);
    assert_eq!(report.actions()[0].kind(), "manifest");
    let error = report.actions()[0]
        .error()
        .expect("panic must be reported as an action error");
    assert!(
        error.contains("panicked") && error.contains("panic during DA spool action"),
        "unexpected panic report: {error}"
    );
    assert_eq!(report.actions()[1].kind(), "receipt_log");
    assert!(report.actions()[1].error().is_none());
    let response = da_spool_rejection_response(&report, ResponseFormat::Json)
        .expect("panic report must fail closed");
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}
#[test]
fn da_spool_batch_skips_commit_after_artifact_error() {
    let independent_marker = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let commit_marker = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut batch = DaSpoolBatch::new();
    batch.push(DaSpoolAction::new("manifest", || {
        Err("disk full".to_owned())
    }));
    let independent_marker_for_action = Arc::clone(&independent_marker);
    batch.push(DaSpoolAction::new("taikai_envelope", move || {
        independent_marker_for_action.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(DaSpoolActionOutput::None)
    }));
    let commit_marker_for_action = Arc::clone(&commit_marker);
    batch.push_commit(DaSpoolAction::new("receipt_log", move || {
        commit_marker_for_action.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(DaSpoolActionOutput::None)
    }));

    let report = batch.execute_sync();

    assert_eq!(
        independent_marker.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "independent artifact actions should still complete"
    );
    assert_eq!(
        commit_marker.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "a failed artifact must prevent durable receipt publication"
    );
    assert_eq!(report.actions().len(), 2);
    assert_eq!(report.actions()[0].kind(), "manifest");
    assert_eq!(report.actions()[1].kind(), "taikai_envelope");
}
#[test]
fn da_spool_batch_runs_commit_after_artifacts_succeed() {
    let order = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut batch = DaSpoolBatch::new();
    let order_for_artifact = Arc::clone(&order);
    batch.push(DaSpoolAction::new("taikai_envelope", move || {
        order_for_artifact
            .lock()
            .expect("order lock")
            .push("artifact");
        Ok(DaSpoolActionOutput::None)
    }));
    let order_for_commit = Arc::clone(&order);
    batch.push_commit(DaSpoolAction::new("receipt_log", move || {
        order_for_commit.lock().expect("order lock").push("commit");
        Ok(DaSpoolActionOutput::None)
    }));

    let report = batch.execute_sync();

    assert_eq!(
        *order.lock().expect("order lock"),
        vec!["artifact", "commit"]
    );
    assert_eq!(report.actions().len(), 2);
    assert!(
        report
            .actions()
            .iter()
            .all(|action| action.error().is_none())
    );
}
#[test]
fn a_refused_commit_keeps_its_status() {
    let mut batch = DaSpoolBatch::new();
    batch.push_commit(DaSpoolAction::new("receipt_log", || {
        let busy = std::io::Error::new(ErrorKind::WouldBlock, "stream busy");
        let (status, message) = publication_failure(&busy);
        Ok(DaSpoolActionOutput::Refused(status, message))
    }));
    let report = batch.execute_sync();
    let response = da_spool_rejection_response(&report, ResponseFormat::Json).unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let taken = std::io::Error::from(ErrorKind::AlreadyExists);
    assert_eq!(publication_failure(&taken).0, StatusCode::CONFLICT);
}
#[tokio::test]
async fn da_spooler_reports_action_panic_before_ack() {
    let spooler = DaSpooler::spawn(
        NonZeroUsize::new(4).expect("non-zero queue"),
        NonZeroUsize::new(2).expect("non-zero batch"),
        crate::routing::MaybeTelemetry::disabled(),
    );
    let mut batch = DaSpoolBatch::new();
    batch.push(DaSpoolAction::new(
        "pdp_commitment",
        || -> Result<DaSpoolActionOutput, String> {
            std::panic::panic_any(1234_u64);
        },
    ));
    let report = spooler.submit(batch).await;
    assert_eq!(report.actions().len(), 1);
    assert_eq!(report.actions()[0].kind(), "pdp_commitment");
    let error = report.actions()[0]
        .error()
        .expect("panic must be reported before acknowledgement");
    assert!(
        error.contains("panicked") && error.contains("non-string panic payload"),
        "unexpected panic report: {error}"
    );
    let response = da_spool_rejection_response(&report, ResponseFormat::Json)
        .expect("panic report must fail closed");
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}
#[test]
fn load_manifest_from_spool_locates_ticket() {
    let dir = tempdir().expect("dir");
    let context = sample_manifest_context_for(BlobClass::NexusLaneSidecar);
    let ticket = context.artifacts.storage_ticket;
    let path = spool_artifact_path_for_key(
        dir.path(),
        "manifest-",
        context.request.lane_id,
        context.request.epoch,
        context.request.sequence,
        &ticket,
        *context.artifacts.fingerprint.as_bytes(),
    );
    fs::write(&path, &context.artifacts.encoded).expect("manifest file");
    let bytes = persistence::load_manifest_from_spool(dir.path(), &ticket).expect("manifest bytes");
    assert_eq!(bytes, context.artifacts.encoded);
    let missing = StorageTicketId::new([0x55; 32]);
    let err =
        persistence::load_manifest_from_spool(dir.path(), &missing).expect_err("missing ticket");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
}
#[test]
fn load_pdp_commitment_from_spool_locates_ticket() {
    let dir = tempdir().expect("dir");
    let ticket = StorageTicketId::new([0x99; 32]);
    let path = spool_artifact_path(dir.path(), "pdp-commitment-", &ticket, 2, [0x55; 32]);
    let commitment = sample_pdp_commitment_for_tests();
    let bytes = encode_pdp_commitment_bytes(&commitment).expect("encode commitment");
    fs::write(&path, &bytes).expect("commitment file");
    let loaded =
        persistence::load_pdp_commitment_from_spool(dir.path(), &ticket).expect("commitment");
    assert_eq!(loaded, bytes);
    let missing = StorageTicketId::new([0x55; 32]);
    let err = persistence::load_pdp_commitment_from_spool(dir.path(), &missing)
        .expect_err("missing commitment");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
}
#[test]
fn load_manifest_from_spool_ignores_unrelated_flat_artifacts() {
    let dir = tempdir().expect("dir");
    let context = sample_manifest_context_for(BlobClass::NexusLaneSidecar);
    let ticket = context.artifacts.storage_ticket;
    let path = spool_artifact_path_for_key(
        dir.path(),
        "manifest-",
        context.request.lane_id,
        context.request.epoch,
        context.request.sequence,
        &ticket,
        *context.artifacts.fingerprint.as_bytes(),
    );
    fs::write(&path, &context.artifacts.encoded).expect("manifest file");
    fs::create_dir(dir.path().join("manifest-malformed.norito"))
        .expect("create unrelated malformed flat artifact");
    let loaded = persistence::load_manifest_from_spool(dir.path(), &ticket)
        .expect("ticket-indexed manifest");
    assert_eq!(loaded, context.artifacts.encoded);
}
#[test]
fn load_manifest_from_spool_rejects_manifest_shaped_directory() {
    let dir = tempdir().expect("dir");
    let ticket = StorageTicketId::new([0x77; 32]);
    let path = spool_artifact_path(dir.path(), "manifest-", &ticket, 2, [0x44; 32]);
    fs::create_dir(path).expect("create manifest-shaped directory");
    let err = persistence::load_manifest_from_spool(dir.path(), &ticket)
        .expect_err("manifest-shaped directory must fail closed");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        err.to_string().contains("is not a direct regular file"),
        "unexpected error: {err}"
    );
}
#[test]
fn load_manifest_from_spool_rejects_body_ticket_mismatch() {
    let dir = tempdir().expect("dir");
    let context = sample_manifest_context_for(BlobClass::NexusLaneSidecar);
    let ticket = context.artifacts.storage_ticket;
    let path = spool_artifact_path_for_key(
        dir.path(),
        "manifest-",
        context.request.lane_id,
        context.request.epoch,
        context.request.sequence,
        &ticket,
        *context.artifacts.fingerprint.as_bytes(),
    );
    let mut manifest = context.artifacts.manifest.clone();
    manifest.storage_ticket = StorageTicketId::new([0x99; 32]);
    let bytes = to_bytes(&manifest).expect("encode mismatched manifest");
    fs::write(&path, bytes).expect("manifest file");
    let err = persistence::load_manifest_from_spool(dir.path(), &ticket)
        .expect_err("body ticket mismatch must fail");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
}
#[test]
fn load_manifest_from_spool_rejects_fingerprint_mismatch() {
    let dir = tempdir().expect("dir");
    let context = sample_manifest_context_for(BlobClass::NexusLaneSidecar);
    let ticket = context.artifacts.storage_ticket;
    let path = spool_artifact_path_for_key(
        dir.path(),
        "manifest-",
        context.request.lane_id,
        context.request.epoch,
        context.request.sequence,
        &ticket,
        *context.artifacts.fingerprint.as_bytes(),
    );
    let mut manifest = context.artifacts.manifest.clone();
    manifest.blob_hash = BlobDigest::new([0xA5; 32]);
    fs::write(
        &path,
        to_bytes(&manifest).expect("encode tampered manifest"),
    )
    .expect("manifest file");
    let err = persistence::load_manifest_from_spool(dir.path(), &ticket)
        .expect_err("canonical manifest fingerprint mismatch must fail");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
}
#[cfg(unix)]
#[test]
fn load_manifest_from_spool_rejects_ticket_shard_symlink() {
    use std::os::unix::fs::symlink;
    let dir = tempdir().expect("dir");
    let context = sample_manifest_context_for(BlobClass::NexusLaneSidecar);
    let ticket = context.artifacts.storage_ticket;
    let ticket_hex = hex::encode(ticket.as_bytes());
    let artifacts_dir = dir.path().join("artifacts");
    fs::create_dir(&artifacts_dir).expect("create artifact index");
    let external_shard = dir.path().join("external-shard");
    let external_ticket = external_shard.join(&ticket_hex);
    fs::create_dir_all(&external_ticket).expect("create external ticket directory");
    fs::write(
        external_ticket.join("manifest.norito"),
        &context.artifacts.encoded,
    )
    .expect("write external manifest");
    symlink(&external_shard, artifacts_dir.join(&ticket_hex[..2]))
        .expect("create ticket shard symlink");
    let err = persistence::load_manifest_from_spool(dir.path(), &ticket)
        .expect_err("ticket shard symlink must fail closed");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        err.to_string().contains("DA spool path"),
        "unexpected ticket shard error: {err}"
    );
}
#[test]
fn load_pdp_commitment_from_spool_ignores_unrelated_flat_artifacts() {
    let dir = tempdir().expect("dir");
    let ticket = StorageTicketId::new([0x99; 32]);
    let path = spool_artifact_path(dir.path(), "pdp-commitment-", &ticket, 2, [0x55; 32]);
    let commitment = sample_pdp_commitment_for_tests();
    let bytes = encode_pdp_commitment_bytes(&commitment).expect("encode commitment");
    fs::write(path, &bytes).expect("commitment");
    fs::create_dir(dir.path().join("pdp-commitment-malformed.norito"))
        .expect("create unrelated malformed flat artifact");
    let loaded =
        persistence::load_pdp_commitment_from_spool(dir.path(), &ticket).expect("commitment");
    assert_eq!(loaded, bytes);
}
#[test]
fn load_pdp_commitment_from_spool_rejects_commitment_shaped_directory() {
    let dir = tempdir().expect("dir");
    let ticket = StorageTicketId::new([0x99; 32]);
    let path = spool_artifact_path(dir.path(), "pdp-commitment-", &ticket, 2, [0x55; 32]);
    fs::create_dir(path).expect("create PDP-shaped directory");
    let err = persistence::load_pdp_commitment_from_spool(dir.path(), &ticket)
        .expect_err("PDP-shaped directory must fail closed");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        err.to_string().contains("is not a direct regular file"),
        "unexpected error: {err}"
    );
}
#[cfg(unix)]
#[test]
fn load_pdp_commitment_from_spool_rejects_spool_dir_symlink() {
    use std::os::unix::fs::symlink;
    let dir = tempdir().expect("dir");
    let target = dir.path().join("pdp-spool-target");
    fs::create_dir(&target).expect("create target directory");
    let spool = dir.path().join("pdp-spool-link");
    symlink(&target, &spool).expect("create PDP spool symlink");
    let ticket = StorageTicketId::new([0x99; 32]);
    let err = persistence::load_pdp_commitment_from_spool(&spool, &ticket)
        .expect_err("symlinked PDP spool root must reject");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        err.to_string().contains("DA spool path"),
        "unexpected PDP load error: {err}"
    );
    assert!(
        fs::symlink_metadata(&spool)
            .expect("inspect spool symlink")
            .file_type()
            .is_symlink(),
        "failed load should leave spool symlink visible"
    );
    assert!(
        target.exists(),
        "spool symlink target should not be removed"
    );
}
#[test]
fn load_pdp_commitment_from_spool_rejects_invalid_body() {
    let dir = tempdir().expect("dir");
    let ticket = StorageTicketId::new([0x99; 32]);
    let path = spool_artifact_path(dir.path(), "pdp-commitment-", &ticket, 2, [0x55; 32]);
    let mut commitment = sample_pdp_commitment_for_tests();
    commitment.manifest_digest = [0; 32];
    fs::write(
        &path,
        encode_pdp_commitment_bytes(&commitment).expect("encode commitment"),
    )
    .expect("commitment file");
    let err = persistence::load_pdp_commitment_from_spool(dir.path(), &ticket)
        .expect_err("invalid PDP body must fail");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
}
#[test]
fn pdp_commitment_header_value_matches_base64_payload() {
    let commitment = sample_pdp_commitment_for_tests();
    let bytes = encode_pdp_commitment_bytes(&commitment).expect("encode commitment");
    let header_value = pdp_commitment_header_value(&bytes).expect("header value");
    let expected = BASE64.encode(bytes);
    assert_eq!(header_value.to_str().expect("utf8 header"), expected);
}
#[test]
fn manifest_response_pdp_header_is_optional_when_missing() {
    let dir = tempdir().expect("dir");
    let (_context, manifest_artifact, manifest_hash) = write_sample_manifest_artifact(dir.path());
    let response = utils::respond_value_with_format(
        &(Value::Object(BTreeMap::default())),
        ResponseFormat::Json,
    );
    let response = attach_pdp_commitment_header_from_spool(
        dir.path(),
        &manifest_artifact,
        &manifest_hash,
        response,
        ResponseFormat::Json,
    )
    .expect("missing PDP commitment should remain optional");
    assert!(
        !response
            .headers()
            .contains_key(HeaderName::from_static(HEADER_SORA_PDP_COMMITMENT)),
        "missing PDP commitment must not attach a header"
    );
}
#[test]
fn manifest_response_attaches_pdp_commitment_header() {
    let dir = tempdir().expect("dir");
    let (context, manifest_artifact, manifest_hash) = write_sample_manifest_artifact(dir.path());
    let ticket = context.artifacts.storage_ticket;
    let mut commitment = sample_pdp_commitment_for_tests();
    commitment.manifest_digest = *manifest_hash.as_bytes();
    let bytes = encode_pdp_commitment_bytes(&commitment).expect("encode commitment");
    let path = spool_artifact_path_for_key(
        dir.path(),
        "pdp-commitment-",
        context.request.lane_id,
        context.request.epoch,
        context.request.sequence,
        &ticket,
        *context.artifacts.fingerprint.as_bytes(),
    );
    fs::write(&path, &bytes).expect("commitment file");
    let response = utils::respond_value_with_format(
        &(Value::Object(BTreeMap::default())),
        ResponseFormat::Json,
    );
    let response = attach_pdp_commitment_header_from_spool(
        dir.path(),
        &manifest_artifact,
        &manifest_hash,
        response,
        ResponseFormat::Json,
    )
    .expect("valid PDP commitment should attach");
    let header = response
        .headers()
        .get(HeaderName::from_static(HEADER_SORA_PDP_COMMITMENT))
        .expect("PDP commitment header");
    assert_eq!(header.to_str().expect("header utf8"), BASE64.encode(bytes));
}
#[test]
fn manifest_response_rejects_corrupt_pdp_commitment_sidecar() {
    let dir = tempdir().expect("dir");
    let (context, manifest_artifact, manifest_hash) = write_sample_manifest_artifact(dir.path());
    let ticket = context.artifacts.storage_ticket;
    let path = spool_artifact_path_for_key(
        dir.path(),
        "pdp-commitment-",
        context.request.lane_id,
        context.request.epoch,
        context.request.sequence,
        &ticket,
        *context.artifacts.fingerprint.as_bytes(),
    );
    fs::write(&path, b"not a PDP commitment").expect("commitment file");
    let response = utils::respond_value_with_format(
        &(Value::Object(BTreeMap::default())),
        ResponseFormat::Json,
    );
    let err = attach_pdp_commitment_header_from_spool(
        dir.path(),
        &manifest_artifact,
        &manifest_hash,
        response,
        ResponseFormat::Json,
    )
    .expect_err("corrupt PDP commitment should fail manifest response");
    let response = axum::response::IntoResponse::into_response(err);
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}
#[test]
fn da_manifest_response_reports_a_ticket_without_a_manifest() {
    let dir = tempdir().expect("dir");
    let ticket = StorageTicketId::new([0x5A; 32]);
    let error = da_manifest_response(dir.path(), &ticket, ResponseFormat::Json)
        .expect_err("an unknown ticket has no manifest");
    let response = axum::response::IntoResponse::into_response(error);
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
#[test]
fn manifest_response_rejects_pdp_commitment_manifest_digest_mismatch() {
    let dir = tempdir().expect("dir");
    let (context, manifest_artifact, manifest_hash) = write_sample_manifest_artifact(dir.path());
    let ticket = context.artifacts.storage_ticket;
    let mut commitment = sample_pdp_commitment_for_tests();
    commitment.manifest_digest = *manifest_hash.as_bytes();
    commitment.manifest_digest[0] ^= 0xFF;
    let bytes = encode_pdp_commitment_bytes(&commitment).expect("encode commitment");
    let path = spool_artifact_path_for_key(
        dir.path(),
        "pdp-commitment-",
        context.request.lane_id,
        context.request.epoch,
        context.request.sequence,
        &ticket,
        *context.artifacts.fingerprint.as_bytes(),
    );
    fs::write(&path, &bytes).expect("digest-mismatched PDP commitment");
    let response = utils::respond_value_with_format(
        &(Value::Object(BTreeMap::default())),
        ResponseFormat::Json,
    );
    let err = attach_pdp_commitment_header_from_spool(
        dir.path(),
        &manifest_artifact,
        &manifest_hash,
        response,
        ResponseFormat::Json,
    )
    .expect_err("wrong-digest PDP commitment should fail manifest response");
    let response = axum::response::IntoResponse::into_response(err);
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}
fn sample_stream_transaction() -> MetadataEntry {
    MetadataEntry::new(
        "taikai.stream_transaction",
        Hash::new(b"stream").to_string().into_bytes(),
        MetadataVisibility::Public,
    )
}
fn taikai_metadata() -> ExtraMetadata {
    ExtraMetadata {
        items: vec![
            MetadataEntry::new(
                taikai::META_TAIKAI_EVENT_ID,
                b"global-keynote".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_STREAM_ID,
                b"stage-a".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_RENDITION_ID,
                b"1080p".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_TRACK_KIND,
                b"video".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_TRACK_CODEC,
                b"av1-main".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_TRACK_BITRATE,
                b"8000".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_TRACK_RESOLUTION,
                b"1920x1080".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_SEGMENT_SEQUENCE,
                b"42".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_SEGMENT_START,
                b"3600000".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_SEGMENT_DURATION,
                b"2000000".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_WALLCLOCK_MS,
                b"1702560000000".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_INGEST_LATENCY_MS,
                b"120".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                taikai::META_TAIKAI_INGEST_NODE_ID,
                b"ingest-node-1".to_vec(),
                MetadataVisibility::Public,
            ),
        ],
    }
}
#[test]
fn taikai_availability_defaults_without_trm() {
    let metadata = taikai_metadata();
    let availability = taikai::taikai_availability_from_metadata(&metadata, None).expect("derive");
    assert!(availability.is_none());
}
#[test]
fn taikai_availability_uses_trm_payload() {
    let metadata = taikai_metadata();
    let mut manifest = sample_trm_manifest();
    manifest.renditions[0].availability_class = TaikaiAvailabilityClass::Warm;
    let bytes = to_bytes(&manifest).expect("encode trm");
    let availability = taikai::taikai_availability_from_metadata(&metadata, Some(&bytes))
        .expect("derive")
        .expect("class");
    assert_eq!(availability, TaikaiAvailabilityClass::Warm);
}

#[test]
fn taikai_availability_rejects_duplicate_consumed_metadata() {
    let mut metadata = taikai_metadata();
    metadata.items.push(MetadataEntry::new(
        taikai::META_TAIKAI_EVENT_ID,
        b"shadow-event".to_vec(),
        MetadataVisibility::Public,
    ));
    let bytes = to_bytes(&sample_trm_manifest()).expect("encode trm");
    let err = taikai::taikai_availability_from_metadata(&metadata, Some(&bytes))
        .expect_err("duplicate Taikai metadata must reject before routing selection");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(
        err.1.contains("metadata entry must appear at most once"),
        "unexpected duplicate-metadata error: {}",
        err.1
    );
}

#[test]
fn taikai_availability_rejects_rendition_window_that_misses_segment() {
    let metadata = taikai_metadata();
    let mut manifest = sample_trm_manifest();
    manifest.renditions[0].ssm_range = TaikaiSegmentWindow::new(50, 64);
    let bytes = to_bytes(&manifest).expect("encode trm");
    let err = taikai::taikai_availability_from_metadata(&metadata, Some(&bytes))
        .expect_err("out-of-window rendition must not select a retention policy");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(
        err.1.contains("rendition `1080p` signing window"),
        "unexpected error: {}",
        err.1
    );
}
#[test]
fn taikai_ingest_tags_include_availability_and_proof_policy() {
    fn value_for(metadata: &ExtraMetadata, key: &str) -> String {
        let entry = metadata
            .items
            .iter()
            .find(|entry| entry.key == key)
            .unwrap_or_else(|| panic!("missing metadata entry `{key}`"));
        String::from_utf8(entry.value.clone()).expect("utf8 value")
    }

    let mut metadata = taikai_metadata();
    metadata.items.extend([
        MetadataEntry::new(
            taikai::META_TAIKAI_AVAILABILITY_CLASS,
            b"hot".to_vec(),
            MetadataVisibility::Public,
        ),
        MetadataEntry::new(
            taikai::META_TAIKAI_AVAILABILITY_CLASS,
            b"warm".to_vec(),
            MetadataVisibility::Public,
        ),
    ]);
    let retention = RetentionPolicy {
        hot_retention_secs: 3_600,
        cold_retention_secs: 12 * 60 * 60,
        required_replicas: 4,
        storage_class: StorageClass::Warm,
        governance_tag: GovernanceTag::new("da.taikai.test"),
    };
    taikai::apply_taikai_ingest_tags(
        &mut metadata,
        Some(TaikaiAvailabilityClass::Cold),
        &retention,
        1024,
    );
    assert_eq!(
        value_for(&metadata, taikai::META_TAIKAI_AVAILABILITY_CLASS),
        "cold"
    );
    assert_eq!(
        metadata
            .items
            .iter()
            .filter(|entry| entry.key == taikai::META_TAIKAI_AVAILABILITY_CLASS)
            .count(),
        1,
        "server-derived tags must replace every submitted copy"
    );
    assert_eq!(value_for(&metadata, taikai::META_DA_PROOF_TIER), "warm");
    assert_eq!(
        value_for(&metadata, taikai::META_TAIKAI_REPLICATION_REPLICAS),
        "4"
    );
    assert_eq!(
        value_for(&metadata, taikai::META_TAIKAI_REPLICATION_STORAGE),
        "warm"
    );
    assert_eq!(
        value_for(&metadata, taikai::META_TAIKAI_REPLICATION_HOT_SECS),
        "3600"
    );
    assert_eq!(
        value_for(&metadata, taikai::META_TAIKAI_REPLICATION_COLD_SECS),
        "43200"
    );
    assert_eq!(
        value_for(&metadata, taikai::META_DA_PDP_SAMPLE_WINDOW),
        "32"
    );
    assert_eq!(
        value_for(&metadata, taikai::META_DA_POTR_SAMPLE_WINDOW),
        "32"
    );
}
fn taikai_manifest_fixture() -> (DaIngestRequest, ManifestArtifacts) {
    let mut request = sample_request();
    request.metadata = taikai_metadata();
    let canonical = normalize_payload(&request).expect("normalize payload");
    let chunk_store = build_chunk_store(&request, canonical.as_slice());
    let mut metadata = request.metadata.clone();
    taikai::apply_taikai_ingest_tags(
        &mut metadata,
        Some(TaikaiAvailabilityClass::Hot),
        &request.retention_policy,
        request.total_size,
    );
    let rent_policy = DaRentPolicyV1::default();
    let manifest = resolve_manifest(
        &request,
        &chunk_store,
        canonical.as_slice(),
        &metadata,
        &request.retention_policy,
        0,
        &rent_policy,
    )
    .expect("manifest");
    (request, manifest)
}
#[test]
fn verify_manifest_rejects_missing_proof_tier() {
    let (request, manifest) = taikai_manifest_fixture();
    let mut tampered = manifest.manifest.clone();
    tampered
        .metadata
        .items
        .retain(|entry| entry.key != taikai::META_DA_PROOF_TIER);
    let err = verify_manifest_against_request(
        &request,
        &tampered,
        &request.retention_policy,
        &tampered.metadata,
        &tampered.chunks,
        manifest.blob_hash,
        manifest.chunk_root,
        &manifest.manifest.rent_quote,
    )
    .expect_err("missing proof tier must be rejected");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
}
fn sample_pdp_commitment_for_tests() -> PdpCommitmentV1 {
    let tree = PdpMerkleTreeV1::from_bytes(&[0x44; 8_193]).expect("fixture PDP tree");
    PdpCommitmentV1::from_tree(
        &tree,
        [0x11; 32],
        ChunkingProfileV1::from_profile(
            chunk_profile_for_request(64 * 1024),
            BLAKE3_256_MULTIHASH_CODE,
        ),
        32,
        1_707_300_000,
    )
    .expect("fixture PDP commitment")
}
fn build_ssm_bytes(
    manifest_hash: BlobDigest,
    car_digest: BlobDigest,
    envelope_hash: BlobDigest,
    segment_sequence: u64,
    generated_at_unix: u64,
) -> Vec<u8> {
    build_ssm_with_mutation(
        manifest_hash,
        car_digest,
        envelope_hash,
        segment_sequence,
        generated_at_unix,
        Algorithm::Ed25519,
        |_| {},
    )
}
fn build_ssm_bytes_with_publisher_algorithm(
    manifest_hash: BlobDigest,
    car_digest: BlobDigest,
    envelope_hash: BlobDigest,
    segment_sequence: u64,
    generated_at_unix: u64,
    publisher_algorithm: Algorithm,
) -> Vec<u8> {
    build_ssm_with_mutation(
        manifest_hash,
        car_digest,
        envelope_hash,
        segment_sequence,
        generated_at_unix,
        publisher_algorithm,
        |_| {},
    )
}
fn build_ssm_with_mutation<F>(
    manifest_hash: BlobDigest,
    car_digest: BlobDigest,
    envelope_hash: BlobDigest,
    segment_sequence: u64,
    generated_at_unix: u64,
    publisher_algorithm: Algorithm,
    mutate_body: F,
) -> Vec<u8>
where
    F: FnOnce(&mut TaikaiSegmentSigningBodyV1),
{
    let stream = iroha_data_model::taikai::TaikaiStreamBindingV1::new(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"stream")),
    );
    let publisher = checked_random_keypair_with_algorithm(publisher_algorithm);
    let publisher_account = AccountId::new(publisher.public_key().clone());
    let mut body = TaikaiSegmentSigningBodyV1::new(
        envelope_hash,
        manifest_hash,
        car_digest,
        segment_sequence,
        publisher_account,
        publisher.public_key().clone(),
        generated_at_unix * 1_000,
        stream,
    );
    mutate_body(&mut body);
    let signature = checked_taikai_segment_signature(publisher.private_key(), &body);
    let manifest = TaikaiSegmentSigningManifestV1::new(body, signature);
    to_bytes(&manifest).expect("encode signing manifest")
}
fn sample_trm_manifest() -> TaikaiRoutingManifestV1 {
    let event_id = TaikaiEventId::new(Name::from_str("global-keynote").unwrap());
    let stream_id = TaikaiStreamId::new(Name::from_str("stage-a").unwrap());
    let rendition_id = TaikaiRenditionId::new(Name::from_str("1080p").unwrap());
    let route = TaikaiRenditionRouteV1 {
        rendition_id: rendition_id.clone(),
        latest_manifest_hash: BlobDigest::from_hash(blake3_hash(b"manifest")),
        latest_car: TaikaiCarPointer::new(
            "zbafyqra",
            BlobDigest::from_hash(blake3_hash(b"car")),
            131_072,
        ),
        availability_class: TaikaiAvailabilityClass::Hot,
        ssm_range: TaikaiSegmentWindow::new(40, 64),
    };
    TaikaiRoutingManifestV1 {
        version: TaikaiRoutingManifestV1::VERSION,
        event_id,
        stream_id,
        segment_window: TaikaiSegmentWindow::new(0, 64),
        renditions: vec![route],
        alias_binding: TaikaiAliasBinding {
            name: "docs".to_owned(),
            namespace: "sora".to_owned(),
            proof: vec![0xAB, 0xCD],
        },
    }
}
fn sample_trm_bytes() -> Vec<u8> {
    to_bytes(&sample_trm_manifest()).expect("encode trm")
}
fn sample_trm_manifest_for_envelope(
    envelope: &taikai_ingest::EnvelopeArtifacts,
) -> TaikaiRoutingManifestV1 {
    let mut manifest = sample_trm_manifest();
    manifest.segment_window.end_sequence = envelope.telemetry.segment_sequence;
    manifest.renditions[0].ssm_range.end_sequence = envelope.telemetry.segment_sequence;
    manifest.renditions[0].latest_manifest_hash = envelope.ingest.manifest_hash;
    manifest.renditions[0].latest_car = envelope.ingest.car.clone();
    manifest
}
fn taikai_envelope_fixture() -> taikai_ingest::EnvelopeArtifacts {
    let (_, envelope) = taikai_ssm_validation_fixture();
    envelope
}
/// ALICE's sample request with one witness by the fixture key `0x42`, which does not bind
/// ALICE's ID. Tests rely on that pair: the principal tests refuse `0x42` as outside ALICE's
/// controller. The data model's signing constructors refuse a key that does not bind a
/// single-key owner (review DA4), so the witness is pushed by hand (`resign_sample_request`);
/// the signature bytes are those `try_sign` produced.
pub(in crate::da) fn sample_request() -> DaIngestRequest {
    // Golden fixture tests must not depend on OS randomness.
    let payload = b"example".to_vec();
    let mut request = DaIngestRequest {
        network_id: crate::signed_query_test_network_id(),
        owner: ALICE_ID.clone(),
        client_blob_id: BlobDigest::from_hash(blake3::hash(b"blob-id")),
        lane_id: LaneId::new(1),
        epoch: 5,
        sequence: 7,
        blob_class: BlobClass::TaikaiSegment,
        codec: BlobCodec::new("cmaf"),
        erasure_profile: ErasureProfile {
            data_shards: 8,
            parity_shards: 4,
            row_parity_stripes: 0,
            chunk_alignment: 2,
            fec_scheme: FecScheme::Rs12_10,
        },
        retention_policy: RetentionPolicy {
            hot_retention_secs: 3600,
            cold_retention_secs: 10 * 3600,
            required_replicas: 3,
            storage_class: StorageClass::Hot,
            governance_tag: GovernanceTag::new("baseline"),
        },
        chunk_size: 1 << 10,
        total_size: payload.len() as u64,
        payload_hash: BlobDigest::from_hash(blake3::hash(&payload)),
        compression: Compression::Identity,
        norito_manifest: None,
        payload,
        metadata: ExtraMetadata {
            items: vec![MetadataEntry::new(
                "content-type",
                b"video/cmaf".to_vec(),
                MetadataVisibility::Public,
            )],
        },
        signatures: Vec::new(),
        pin_scope_signatures: Vec::new(),
    };
    resign_sample_request(&mut request);
    request
}

/// A positive owner-binding control with the same payload as the unbound sample.
fn bound_sample_request() -> DaIngestRequest {
    let mut request = sample_request();
    request.owner = AccountId::new(request.signatures[0].signer.clone());
    resign_sample_request(&mut request);
    request
}

fn resign_sample_request(request: &mut DaIngestRequest) {
    let keypair = checked_fixture_keypair(vec![0x42; 32], Algorithm::Ed25519);
    request.signatures.clear();
    request.pin_scope_signatures.clear();
    let signature = Signature::try_new(keypair.private_key(), &request.signing_digest())
        .expect("re-sign canonical DA request fixture");
    request.signatures.push(DaIngestSignatureV1 {
        signer: keypair.public_key().clone(),
        signature,
    });
}

/// One pin-scope witness by `key` over `scope` and `commitment_digest`, built by hand. The
/// fixtures sign ALICE's scopes with keys that do not bind her ID, which
/// `DaPinScopeAuthorizationV1::try_sign` refuses (review DA4); the code under test verifies
/// the signature, not the binding.
fn hand_signed_pin_scope(
    scope: DaPinScopeV1,
    commitment_digest: &BlobDigest,
    key: &KeyPair,
) -> DaPinScopeAuthorizationV1 {
    let signature = checked_signature(key.private_key(), &scope.signing_digest(commitment_digest));
    DaPinScopeAuthorizationV1 {
        scope,
        signatures: vec![iroha_data_model::da::ingest::DaPinScopeSignatureV1 {
            signer: key.public_key().clone(),
            signature,
        }],
    }
}

/// Add a pin-scope witness by `key` to `request` by hand, as
/// `DaIngestRequest::try_add_pin_scope_signature` does but without its owner-binding refusal
/// (review DA4), for fixtures whose keys do not bind the request's owner.
fn push_pin_scope_witness(
    request: &mut DaIngestRequest,
    proposal: &DaPinScopeProposalV1,
    key: &KeyPair,
) {
    assert!(
        proposal.matches_authorization(&request.authorization()),
        "pin-scope fixture must match the request authorization"
    );
    assert!(
        request
            .pin_scope_signatures
            .iter()
            .all(|witness| &witness.signer != key.public_key()),
        "pin-scope fixture signer must be new"
    );
    request
        .pin_scope_signatures
        .push(iroha_data_model::da::ingest::DaPinScopeSignatureV1 {
            signer: key.public_key().clone(),
            signature: checked_signature(key.private_key(), &proposal.signing_digest()),
        });
    request
        .pin_scope_signatures
        .sort_by(|left, right| left.signer.cmp(&right.signer));
}

fn signed_pin_intent(
    request: &DaIngestRequest,
    storage_ticket: StorageTicketId,
    manifest_hash: ManifestDigest,
    alias: Option<String>,
) -> DaPinIntent {
    let keypair = checked_fixture_keypair(vec![0x42; 32], Algorithm::Ed25519);
    let authorization = request.authorization();
    let scope = DaPinScopeV1::new(&authorization, storage_ticket, manifest_hash, alias);
    let scope_authorization = hand_signed_pin_scope(scope, &FIXTURE_COMMITMENT_DIGEST, &keypair);
    DaPinIntent::new(authorization, scope_authorization)
}

/// Paired commitment digest that `signed_pin_intent` fixtures sign.
const FIXTURE_COMMITMENT_DIGEST: BlobDigest = BlobDigest::new([0; 32]);

/// A fixture pin intent with both witness sets verified against `commitment_digest`, as
/// selection and persistence take it.
fn verified_pin_intent(
    intent: &DaPinIntent,
    commitment_digest: &BlobDigest,
) -> persistence::VerifiedPinIntent {
    persistence::VerifiedPinIntent::verify(
        intent.clone(),
        commitment_digest,
        intent.lane_id,
        intent.epoch,
        intent.sequence,
        &intent.storage_ticket,
    )
    .expect("fixture pin intent verifies")
}

fn signed_pin_intent_for_manifest(
    request: &DaIngestRequest,
    manifest: &ManifestArtifacts,
    digest: BlobDigest,
) -> DaPinIntent {
    let keypair = checked_fixture_keypair(vec![0x42; 32], Algorithm::Ed25519);
    let scope = build_da_pin_scope(request, manifest.storage_ticket, manifest.manifest_hash)
        .expect("build canonical DA pin scope");
    let scope_authorization = hand_signed_pin_scope(scope, &digest, &keypair);
    build_da_pin_intent(request, scope_authorization)
}

fn seed_da_admission_parameter(app: &crate::SharedAppState, parameter: CustomParameter) {
    let next_height = u64::try_from(app.state.view().height())
        .expect("test state height fits u64")
        .checked_add(1)
        .expect("test block height advances");
    let header = BlockHeader::new(
        NonZeroU64::new(next_height).expect("test block height is non-zero"),
        None,
        None,
        0,
        0,
    );
    let mut block = app.state.block(header);
    let mut transaction = block.transaction();
    transaction
        .world_mut_for_testing()
        .set_parameter_for_testing(Parameter::Custom(parameter))
        .expect("valid fixture parameters");
    transaction.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("commit governed DA admission test parameter");
}

fn da_admission_policy(
    lane_id: LaneId,
    lane_incarnation: Hash,
    producers: Vec<AccountId>,
    current_epoch: u64,
    grace_epoch: Option<u64>,
) -> DaIngestAdmissionPolicyV1 {
    let policy = DaIngestAdmissionPolicyV1 {
        version: DaIngestAdmissionPolicyV1::VERSION,
        revision: 1,
        expected_previous_policy_hash: None,
        lanes: vec![DaIngestAdmissionLaneV1 {
            lane_id,
            lane_incarnation,
            producers,
            current_epoch,
            grace_epoch,
        }],
    };
    policy
        .validate()
        .expect("DA admission test policy must be canonical");
    policy
}

#[tokio::test]
async fn da_ingest_admission_fails_closed_without_governed_policy() {
    let app = crate::mk_app_state_for_tests();
    let error = admission_snapshot_for_request(&app, &ALICE_ID, LaneId::SINGLE, 5)
        .expect_err("DA ingest without a committed policy must fail closed");

    assert_eq!(error.0, StatusCode::SERVICE_UNAVAILABLE);
    assert!(error.1.contains("governance installs an admission policy"));
}

#[tokio::test]
async fn da_ingest_admission_fails_closed_for_malformed_governed_policy() {
    let app = crate::mk_app_state_for_tests();
    seed_da_admission_parameter(
        &app,
        CustomParameter::new(
            DaIngestAdmissionPolicyV1::parameter_id(),
            Json::new("not-a-da-admission-policy"),
        ),
    );

    let error = admission_snapshot_for_request(&app, &ALICE_ID, LaneId::SINGLE, 5)
        .expect_err("malformed committed DA admission policy must fail closed");
    assert_eq!(error.0, StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        error
            .1
            .contains("committed DA ingest admission policy is invalid")
    );
}

#[tokio::test]
async fn da_ingest_admission_rejects_wrong_producer_and_epoch() {
    let app = crate::mk_app_state_for_tests();
    let lane_id = LaneId::SINGLE;
    let incarnation = app
        .state
        .view()
        .lane_incarnation_at_height(
            lane_id,
            u64::try_from(app.state.committed_height()).unwrap() + 1,
        )
        .expect("active canonical DA incarnation");
    let policy = da_admission_policy(lane_id, incarnation, vec![ALICE_ID.clone()], 5, Some(4));
    seed_da_admission_parameter(&app, policy.into_custom_parameter());

    for (owner, epoch, label) in [
        (&*BOB_ID, 5, "unlisted producer"),
        (&*ALICE_ID, 3, "retired epoch"),
        (&*ALICE_ID, 6, "future epoch"),
    ] {
        let error = admission_snapshot_for_request(&app, owner, lane_id, epoch).expect_err(label);
        assert_eq!(error.0, StatusCode::FORBIDDEN, "{label}");
    }
}

#[tokio::test]
async fn da_ingest_admission_accepts_current_and_grace_epochs_for_exact_scope() {
    let app = crate::mk_app_state_for_tests();
    let lane_id = LaneId::SINGLE;
    let incarnation = app
        .state
        .view()
        .lane_incarnation_at_height(
            lane_id,
            u64::try_from(app.state.committed_height()).unwrap() + 1,
        )
        .expect("active canonical DA incarnation");
    let policy = da_admission_policy(lane_id, incarnation, vec![ALICE_ID.clone()], 5, Some(4));
    seed_da_admission_parameter(&app, policy.into_custom_parameter());

    for epoch in [4, 5] {
        admission_snapshot_for_request(&app, &ALICE_ID, lane_id, epoch)
            .unwrap_or_else(|error| panic!("exact admitted epoch {epoch} rejected: {error:?}"));
    }
}

#[path = "tests/principal_binding_tests.rs"]
mod principal_binding_tests;
#[test]
fn compute_da_manifest_artifacts_builds_canonical_pipeline_outputs() {
    let spool = tempdir().expect("assignment spool");
    let mut request = sample_request();
    request.blob_class = BlobClass::NexusLaneSidecar;
    let keypair = checked_fixture_keypair(vec![0x42; 32], Algorithm::Ed25519);
    let digest = request.signing_digest();
    request.signatures[0].signature = checked_signature(keypair.private_key(), &digest);
    let replication_policy = DaReplicationPolicy::default();
    let rent_policy = DaRentPolicyV1::default();
    let nexus = nexus_with_scheme(request.lane_id, DaProofScheme::SorafsPorBlake3);
    let computed = compute_da_manifest_artifacts(
        &request,
        &nexus,
        1,
        None,
        None,
        &replication_policy,
        &rent_policy,
        spool.path(),
        &keypair,
        None,
    )
    .expect("canonical DA compute pipeline");
    crate::frame_test_support::assert_current_frame(
        &computed.manifest.manifest,
        "iroha_data_model::da::manifest::DaManifestV1",
    );
    crate::frame_test_support::assert_current_frame(
        &computed.server_assignment,
        "iroha_torii::da::persistence::DaIngestServerAssignmentV1",
    );
    assert_eq!(computed.proof_scheme, DaProofScheme::SorafsPorBlake3);
    // The canonical PoR tree for b"example" has one chunk, one segment and one leaf.
    // Freeze the algorithm output alongside its policy label, including the final raw digest bit.
    assert_eq!(
        hex::encode(computed.manifest.manifest.chunk_root.as_bytes()),
        "e67e020491c078334a680d449818e63fb958a09a294170f5a9ea9a6e89462010"
    );
    assert_eq!(
        computed.manifest.manifest.chunk_root.as_bytes(),
        computed.chunk_store.por_tree().root()
    );
    assert_eq!(computed.canonical_payload, request.payload);
    assert_eq!(
        computed.manifest.manifest.retention_policy,
        computed.enforced_retention
    );
    assert_eq!(
        computed.manifest.manifest.total_size,
        computed.canonical_payload.len() as u64
    );
    assert_eq!(
        computed.chunk_store.payload_len(),
        computed.canonical_payload.len() as u64
    );
    assert!(computed.taikai_ssm_payload.is_none());
    assert!(computed.taikai_trm_payload.is_none());
    assert!(computed.queued_at_secs > 0);
}

fn governance_assignment_request() -> DaIngestRequest {
    let mut request = sample_request();
    request.blob_class = BlobClass::NexusLaneSidecar;
    request.metadata.items.push(MetadataEntry::new(
        "governance.retry-secret",
        b"freeze-this-plaintext".to_vec(),
        MetadataVisibility::GovernanceOnly,
    ));
    resign_sample_request(&mut request);
    request
}

#[test]
fn paid_media_preflight_reports_a_busy_slot_until_capacity_admission_finishes() {
    let cache = ReplayCache::new(iroha_core::da::ReplayCacheConfig::new());
    let mut request = sample_request();
    request.blob_class = BlobClass::TaikaiSegment;
    request.sequence = 0;
    let lane = LaneEpoch::new(request.lane_id, request.epoch);
    let key = ReplayKey::new(lane, 0, ReplayFingerprint::from([0x81; 32]));
    let (_, reservation) = cache.reserve(key, Instant::now());
    let preflight = || {
        preflight_absent_da_replay_slot(&cache, &request, lane, ResponseFormat::Json)
            .expect("in-flight paid admission is a client retry, not a missing assignment")
    };
    assert_eq!(
        preflight().unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(cache.rollback_reservation(reservation.unwrap()));
    assert!(preflight().is_none());
}

#[test]
fn durable_server_assignment_survives_metadata_key_and_rent_policy_rotation() {
    let spool = tempdir().expect("assignment spool");
    let request = governance_assignment_request();
    let nexus = nexus_with_scheme(request.lane_id, DaProofScheme::SorafsPorBlake3);
    let replication_policy = DaReplicationPolicy::default();
    let operator = checked_fixture_ed25519_keypair(0x52);
    let key = [0xA5; 32];
    let first = compute_da_manifest_artifacts(
        &request,
        &nexus,
        1,
        Some(&key),
        Some("before-rotation"),
        &replication_policy,
        &DaRentPolicyV1::default(),
        spool.path(),
        &operator,
        None,
    )
    .expect("compute initial server assignment");
    let frozen = persistence::load_or_create_da_ingest_server_assignment(
        spool.path(),
        &request,
        operator.public_key(),
        &first.server_assignment,
    )
    .expect("publish initial server assignment");
    let rotated_rent = DaRentPolicyV1 {
        base_rate_per_gib_month: "0.75".parse().expect("rotated rent rate"),
        ..Default::default()
    };
    let recovered = compute_da_manifest_artifacts(
        &request,
        &nexus,
        1,
        None,
        Some("after-rotation"),
        &replication_policy,
        &rotated_rent,
        spool.path(),
        &operator,
        None,
    )
    .expect("recover frozen server assignment without the retired metadata key");
    assert_eq!(recovered.server_assignment, frozen);
    assert_eq!(recovered.manifest.encoded, first.manifest.encoded);
    assert_eq!(recovered.queued_at_secs, first.queued_at_secs);
    assert_eq!(recovered.proof_scheme, first.proof_scheme);
    assert_eq!(
        recovered.manifest.manifest.rent_quote,
        first.manifest.manifest.rent_quote
    );
}

#[test]
fn concurrent_server_assignment_publishers_converge_on_one_replay_slot() {
    let spool = tempdir().expect("assignment spool");
    let request = governance_assignment_request();
    let nexus = nexus_with_scheme(request.lane_id, DaProofScheme::SorafsPorBlake3);
    let replication_policy = DaReplicationPolicy::default();
    let rent_policy = DaRentPolicyV1::default();
    let operator = checked_fixture_ed25519_keypair(0x53);
    let key = [0xB6; 32];
    let first = compute_da_manifest_artifacts(
        &request,
        &nexus,
        1,
        Some(&key),
        Some("primary"),
        &replication_policy,
        &rent_policy,
        spool.path(),
        &operator,
        None,
    )
    .expect("compute first candidate")
    .server_assignment;
    let second = compute_da_manifest_artifacts(
        &request,
        &nexus,
        1,
        Some(&key),
        Some("primary"),
        &replication_policy,
        &rent_policy,
        spool.path(),
        &operator,
        None,
    )
    .expect("compute second candidate")
    .server_assignment;
    assert_ne!(
        first.transformed_metadata, second.transformed_metadata,
        "fresh candidates should exercise independent encryption nonces"
    );
    let (first_result, second_result) = std::thread::scope(|scope| {
        let first_thread = scope.spawn(|| {
            persistence::load_or_create_da_ingest_server_assignment(
                spool.path(),
                &request,
                operator.public_key(),
                &first,
            )
        });
        let second_thread = scope.spawn(|| {
            persistence::load_or_create_da_ingest_server_assignment(
                spool.path(),
                &request,
                operator.public_key(),
                &second,
            )
        });
        (
            first_thread.join().expect("first publisher joins"),
            second_thread.join().expect("second publisher joins"),
        )
    });
    let first_result = first_result.expect("first publisher converges");
    let second_result = second_result.expect("second publisher converges");
    assert_eq!(first_result, second_result);
    assert!(first_result == first || first_result == second);
    persist_exact_assignment(spool.path(), &request, operator.public_key(), &first_result)
        .expect("the selected assignment is idempotent");
    let other = if first_result == first {
        &second
    } else {
        &first
    };
    let conflict = persist_exact_assignment(spool.path(), &request, operator.public_key(), other)
        .expect_err("cannot charge for a losing assignment");
    assert_eq!(conflict.kind(), ErrorKind::AlreadyExists);

    let mut conflicting_request = request.clone();
    conflicting_request.client_blob_id = BlobDigest::new([0xE4; 32]);
    resign_sample_request(&mut conflicting_request);
    let conflict = persistence::load_da_ingest_server_assignment(
        spool.path(),
        &conflicting_request,
        operator.public_key(),
    )
    .expect_err("one replay slot must reject a different signed request digest");
    assert_eq!(conflict.kind(), ErrorKind::AlreadyExists);

    let untrusted_operator = checked_fixture_ed25519_keypair(0x54);
    let untrusted = persistence::load_da_ingest_server_assignment(
        spool.path(),
        &request,
        untrusted_operator.public_key(),
    )
    .expect_err("assignment attestation must be verified against the trusted receipt signer");
    assert_eq!(untrusted.kind(), ErrorKind::InvalidData);
}

/// Persist the server assignment and sign a receipt covering its manifest and PDP.
fn assigned_receipt_candidate(
    spool: &Path,
    request: &DaIngestRequest,
    operator: &KeyPair,
) -> (DaIngestReceipt, DaProofScheme) {
    let nexus = nexus_with_scheme(request.lane_id, DaProofScheme::SorafsPorBlake3);
    let computed = compute_da_manifest_artifacts(
        request,
        &nexus,
        1,
        None,
        None,
        &DaReplicationPolicy::default(),
        &DaRentPolicyV1::default(),
        spool,
        operator,
        None,
    )
    .expect("compute assignment fixture");
    persistence::load_or_create_da_ingest_server_assignment(
        spool,
        request,
        operator.public_key(),
        &computed.server_assignment,
    )
    .expect("persist server assignment");
    let pdp = compute_pdp_commitment(
        &computed.manifest.manifest_hash,
        &computed.manifest.manifest,
        &computed.chunk_store,
        computed.queued_at_secs,
    )
    .expect("compute PDP commitment");
    let pdp_bytes = encode_pdp_commitment_bytes(&pdp).expect("encode PDP commitment");
    let receipt = {
        build_receipt(
            operator,
            request,
            computed.queued_at_secs,
            computed.manifest.blob_hash,
            computed.manifest.chunk_root,
            computed.manifest.manifest_hash,
            computed.manifest.storage_ticket,
            pdp_bytes.clone(),
            computed.manifest.manifest.rent_quote.clone(),
            stripe_layout_from_manifest(&computed.manifest.manifest),
            computed.manifest.manifest.retention_policy.clone(),
        )
        .expect("sign receipt candidate")
    };
    (receipt, computed.proof_scheme)
}

#[test]
fn signed_receipt_assignment_freezes_randomized_mldsa_signature() {
    let spool = tempdir().expect("assignment spool");
    let mut request = sample_request();
    request.blob_class = BlobClass::NexusLaneSidecar;
    resign_sample_request(&mut request);
    let operator = checked_random_keypair_with_algorithm(Algorithm::MlDsa);
    let (first, proof_scheme) = assigned_receipt_candidate(spool.path(), &request, &operator);
    let (second, _) = assigned_receipt_candidate(spool.path(), &request, &operator);
    assert_ne!(first.operator_signature, second.operator_signature);
    let frozen = persistence::load_or_create_da_ingest_signed_receipt(
        spool.path(),
        &request,
        operator.public_key(),
        &first,
    )
    .expect("persist first signed receipt");
    let retried = persistence::load_or_create_da_ingest_signed_receipt(
        spool.path(),
        &request,
        operator.public_key(),
        &second,
    )
    .expect("recover first signed receipt");
    assert_eq!(frozen, first);
    assert_eq!(retried, first);
    assert_eq!(
        persistence::issued_da_commitment(spool.path(), &request, operator.public_key()).unwrap(),
        Some(first.commitment_record(request.sequence, proof_scheme)),
        "scope checks use the original randomized signature",
    );
    let mut foreign = request;
    foreign.sequence += 1;
    assert_eq!(
        persistence::issued_da_commitment(spool.path(), &foreign, operator.public_key()).unwrap(),
        None,
    );
}

#[test]
fn pin_intent_retry_adopts_randomized_mldsa_witness_bytes() {
    let spool = tempdir().expect("pin-intent spool");
    let mut request = sample_request();
    let primary = checked_random_keypair_with_algorithm(Algorithm::MlDsa);
    let pin_signer = checked_random_keypair_with_algorithm(Algorithm::MlDsa);
    request.signatures.clear();
    let request_digest = request.signing_digest();
    request.signatures.push(DaIngestSignatureV1 {
        signer: primary.public_key().clone(),
        signature: checked_signature(primary.private_key(), &request_digest),
    });
    let storage_ticket = StorageTicketId::new([0xD1; 32]);
    let manifest_hash = ManifestDigest::new([0xD2; 32]);
    let scope = DaPinScopeV1::new(
        &request.authorization(),
        storage_ticket,
        manifest_hash,
        None,
    );
    let proposal = DaPinScopeProposalV1::new(scope.clone(), FIXTURE_COMMITMENT_DIGEST);
    push_pin_scope_witness(&mut request, &proposal, &pin_signer);
    let first = build_da_pin_intent(&request, request.pin_scope_authorization(scope.clone()));
    let mut retry = request.clone();
    let retry_digest = retry.signing_digest();
    retry.signatures[0].signature = checked_signature(primary.private_key(), &retry_digest);
    retry.pin_scope_signatures.clear();
    push_pin_scope_witness(&mut retry, &proposal, &pin_signer);
    let second = build_da_pin_intent(&retry, retry.pin_scope_authorization(scope.clone()));
    assert_ne!(to_bytes(&first).unwrap(), to_bytes(&second).unwrap());
    let fingerprint = ReplayFingerprint::from(*storage_ticket.as_bytes());
    persistence::persist_da_pin_intent(
        spool.path(),
        &verified_pin_intent(&first, &FIXTURE_COMMITMENT_DIGEST),
        &FIXTURE_COMMITMENT_DIGEST,
        request.lane_id,
        request.epoch,
        request.sequence,
        &storage_ticket,
        &fingerprint,
    )
    .expect("persist first pin intent");
    persistence::persist_da_pin_intent(
        spool.path(),
        &verified_pin_intent(&second, &FIXTURE_COMMITMENT_DIGEST),
        &FIXTURE_COMMITMENT_DIGEST,
        retry.lane_id,
        retry.epoch,
        retry.sequence,
        &storage_ticket,
        &fingerprint,
    )
    .expect("semantic retry adopts frozen pin intent");
    let frozen = persistence::load_da_pin_intent(
        spool.path(),
        request.lane_id,
        request.epoch,
        request.sequence,
        &storage_ticket,
        &fingerprint,
        &FIXTURE_COMMITMENT_DIGEST,
    )
    .expect("reload frozen pin intent");
    assert_eq!(frozen, first);
    // The stored witnesses cover the paired commitment digest the receipt derives.
    assert!(
        persistence::load_da_pin_intent(
            spool.path(),
            request.lane_id,
            request.epoch,
            request.sequence,
            &storage_ticket,
            &fingerprint,
            &BlobDigest::new([0x01; 32]),
        )
        .is_err()
    );

    let different_pin_signer = checked_random_keypair_with_algorithm(Algorithm::MlDsa);
    let mut conflicting_retry = request.clone();
    conflicting_retry.pin_scope_signatures.clear();
    push_pin_scope_witness(&mut conflicting_retry, &proposal, &different_pin_signer);
    let conflicting = build_da_pin_intent(
        &conflicting_retry,
        conflicting_retry.pin_scope_authorization(scope),
    );
    let error = persistence::select_da_pin_intent_for_persistence(
        spool.path(),
        &verified_pin_intent(&conflicting, &FIXTURE_COMMITMENT_DIGEST),
        &FIXTURE_COMMITMENT_DIGEST,
        request.lane_id,
        request.epoch,
        request.sequence,
        &storage_ticket,
        &fingerprint,
        |_| false,
    )
    .expect_err("a different pin-scope signer set must conflict with the frozen intent");
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
}

/// Retire an admitted producer after the pin write, on either side of a receipt append.
/// Both paths must compare against the writer's actual selected ML-DSA witnesses.
#[test]
fn receipt_pin_retirement_releases_the_selected_pin_before_and_after_append() {
    let mut request = bound_sample_request();
    let signer = checked_random_keypair_with_algorithm(Algorithm::MlDsa);
    request.owner = AccountId::new(signer.public_key().clone());
    request.sequence = 0;
    let lane = request.lane_id;
    let epoch = request.epoch;
    let incarnation = Hash::prehashed([3; 32]);
    let initial = da_admission_policy(lane, incarnation, vec![request.owner.clone()], epoch, None);
    let mut next = initial.clone();
    next.revision += 1;
    next.expected_previous_policy_hash = Some(initial.policy_hash());
    next.lanes[0].current_epoch += 1;
    next.validate_transition(Some(&initial)).unwrap();
    let snapshot = DaIngestAdmissionSnapshot {
        policy: Some(next),
        active_incarnations: BTreeMap::from([(lane, incarnation)]),
    };
    assert!(initial.authorizes(&request.owner, lane, incarnation, epoch));
    assert!(!snapshot.authorizes(&request.owner, lane, epoch));
    let operator = checked_fixture_ed25519_keypair(0x63);
    let receipt = test_receipt(&operator, lane, epoch, 0, 0xE3);
    let record = receipt.commitment_record(0, DaProofScheme::SorafsPorBlake3);
    let fingerprint = receipt_fingerprint(&receipt);
    let digest = record.pin_scope_digest();
    let sign = || {
        let mut signed = request.clone();
        signed.signatures.clear();
        let signature = checked_signature(signer.private_key(), &signed.signing_digest());
        signed.signatures.push(DaIngestSignatureV1 {
            signer: signer.public_key().clone(),
            signature,
        });
        let authorization = signed.authorization();
        let scope = DaPinScopeV1::new(
            &authorization,
            record.storage_ticket,
            record.manifest_hash,
            None,
        );
        let pin = DaPinIntent::new(
            authorization,
            hand_signed_pin_scope(scope, &digest, &signer),
        );
        verified_pin_intent(&pin, &digest)
    };
    let first = sign();
    let retry = sign();
    assert_ne!(first, retry);
    for appended in [false, true] {
        let spool = tempdir().unwrap();
        let path = persistence::persist_da_pin_intent(
            spool.path(),
            &first,
            &digest,
            lane,
            epoch,
            0,
            &record.storage_ticket,
            &fingerprint,
        )
        .unwrap()
        .unwrap();
        let mut batch = DaSpoolBatch::new();
        let selected = queue_da_receipt_pin(
            &mut batch,
            spool.path().to_owned(),
            &record,
            digest,
            fingerprint,
            retry.clone(),
        );
        let report = batch.execute_sync();
        assert_eq!(report.actions()[0].error(), None);
        assert_eq!(selected.get(), Some(&first));
        assert!(path.is_file());
        let cursor = Arc::new(ReplayCursorStore::in_memory());
        let log = open_receipt_log(spool.path(), &cursor, &operator).unwrap();
        let key = LaneEpoch::new(lane, epoch);
        let cache = Arc::new(ReplayCache::new(iroha_core::da::ReplayCacheConfig::new()));
        let (_, reservation) = cache.reserve(ReplayKey::new(key, 0, fingerprint), Instant::now());
        let mut replay = FreshReplayReservation::new(Arc::clone(&cache), reservation.unwrap());
        if appended {
            log.append(key, 0, &receipt, fingerprint).unwrap();
            assert_eq!(log.indexed_sequence_for(key), Some(0));
        }
        let commit = DaReceiptCommit {
            log: &log,
            replay: &mut replay,
            spool_dir: spool.path(),
            selected: selected.get(),
        };
        assert_eq!(
            commit.retire(
                &snapshot,
                |_| {
                    assert!(log.indexed_sequence_for(key).is_none());
                    assert!(cursor.highest_sequences().is_empty());
                    assert!(path.is_file());
                    None
                },
                "retired".into()
            ),
            "retired"
        );
        drop(replay);
        assert_eq!(cache.len_for_lane_epoch(key), 0);
        assert!(!path.exists());
    }
    let mut batch = DaSpoolBatch::new();
    let selected = queue_da_receipt_pin(
        &mut batch,
        PathBuf::new(),
        &record,
        digest,
        fingerprint,
        retry.clone(),
    );
    assert_eq!(batch.execute_sync().actions()[0].error(), None);
    assert_eq!(selected.get(), Some(&retry));
    assert_eq!(
        retired_da_receipt_error(
            &snapshot,
            Path::new(""),
            selected.get(),
            |_| None,
            "retired".into()
        ),
        "retired"
    );
}

/// Exercise the pin-only append-error path with a real receipt published before a failed
/// cursor journal write. Recovery must adopt the receipt before consulting current policy.
#[test]
fn receipt_pin_retirement_reconciles_a_published_append_error_before_unlink() {
    let mut request = bound_sample_request();
    request.sequence = 0;
    resign_sample_request(&mut request);
    let lane = request.lane_id;
    let epoch = request.epoch;
    let lane_epoch = LaneEpoch::new(lane, epoch);
    let incarnation = Hash::prehashed([7; 32]);
    let operator = checked_fixture_ed25519_keypair(0x69);
    let receipt = test_receipt(&operator, lane, epoch, 0, 0xE9);
    let fingerprint = receipt_fingerprint(&receipt);
    let key = ReplayKey::new(lane_epoch, 0, fingerprint);
    let record = receipt.commitment_record(0, DaProofScheme::SorafsPorBlake3);
    let digest = record.pin_scope_digest();
    let auth = request.authorization();
    let scope = DaPinScopeV1::new(&auth, record.storage_ticket, record.manifest_hash, None);
    let signer = checked_fixture_ed25519_keypair(0x42);
    let pin = DaPinIntent::new(auth, hand_signed_pin_scope(scope, &digest, &signer));
    let selected = verified_pin_intent(&pin, &digest);

    let policy = |current, grace, producers| {
        Some(da_admission_policy(
            lane,
            incarnation,
            producers,
            current,
            grace,
        ))
    };
    #[derive(Clone, Copy)]
    enum Case {
        Authorized,
        PaidStream,
        MissingPolicy,
        OtherProducerGrace,
        ArchiveFailure,
        Retired,
        PendingAuthorization,
    }
    for case in [
        Case::Authorized,
        Case::PaidStream,
        Case::MissingPolicy,
        Case::OtherProducerGrace,
        Case::ArchiveFailure,
        Case::Retired,
        Case::PendingAuthorization,
    ] {
        let policy = match case {
            Case::Authorized => policy(epoch, None, vec![request.owner.clone()]),
            Case::MissingPolicy => None,
            Case::OtherProducerGrace => policy(epoch + 1, Some(epoch), vec![BOB_ID.clone()]),
            _ => policy(epoch + 1, None, vec![request.owner.clone()]),
        };
        let block_archive = matches!(case, Case::ArchiveFailure);
        let keep_receipt = !matches!(case, Case::Retired | Case::PendingAuthorization);
        // A pending request owns no selected slot, even if one is on disk.
        let keep_pin = !matches!(case, Case::Retired | Case::OtherProducerGrace);
        let spool = tempdir().unwrap();
        let cursor_dir = spool.path().join("cursors");
        let cursor = Arc::new(ReplayCursorStore::empty(cursor_dir.clone()).unwrap());
        let log = open_receipt_log(spool.path(), &cursor, &operator).unwrap();
        let pin_path = persistence::persist_da_pin_intent(
            spool.path(),
            &selected,
            &digest,
            lane,
            epoch,
            0,
            &record.storage_ticket,
            &fingerprint,
        )
        .unwrap()
        .unwrap();
        let cache = Arc::new(ReplayCache::new(iroha_core::da::ReplayCacheConfig::new()));
        let (_, reservation) = cache.reserve(key, Instant::now());
        let mut replay = FreshReplayReservation::new(Arc::clone(&cache), reservation.unwrap());

        cursor.displace_journal_for_test();
        let append_error = log
            .append(lane_epoch, 0, &receipt, fingerprint)
            .unwrap_err()
            .to_string();
        assert!(append_error.contains("failed to persist receipt cursor"));
        let published = log
            .duplicate_receipt_path(lane_epoch, 0, fingerprint)
            .unwrap()
            .unwrap();
        assert!(cursor.highest_sequences().is_empty());
        cursor.restore_journal_for_test();
        if block_archive {
            let archive = spool.path().join("retired-da-receipts-v1");
            fs::create_dir_all(&archive).unwrap();
            fs::write(archive.join(published.file_name().unwrap()), b"conflict").unwrap();
        }
        let error = DaReceiptCommit {
            log: &log,
            replay: &mut replay,
            spool_dir: spool.path(),
            selected: (!matches!(case, Case::PendingAuthorization)).then_some(&selected),
        }
        .recover_append_error(
            key,
            &request.owner,
            || {
                assert_eq!(log.indexed_sequence_for(lane_epoch), Some(0));
                assert_eq!(cursor.highest_sequences(), vec![(lane_epoch, 0)]);
                assert!(pin_path.is_file());
                if matches!(case, Case::PaidStream) {
                    return Ok(None);
                }
                Ok(Some(DaIngestAdmissionSnapshot {
                    policy,
                    active_incarnations: BTreeMap::from([(lane, incarnation)]),
                }))
            },
            |_| {
                assert!(!keep_pin);
                assert_eq!(published.is_file(), keep_receipt);
                assert_eq!(
                    cache.len_for_lane_epoch(lane_epoch),
                    usize::from(keep_receipt)
                );
                assert!(pin_path.is_file());
                None
            },
            append_error.clone(),
        );
        if block_archive {
            assert!(
                error.starts_with(&format!(
                    "{append_error}; failed to retire superseded DA replay windows"
                )),
                "{error}"
            );
        } else {
            assert_eq!(error, append_error);
        }
        drop(replay);
        assert_eq!(pin_path.is_file(), keep_pin);
        assert_eq!(published.is_file(), keep_receipt);
        assert_eq!(
            log.indexed_sequence_for(lane_epoch),
            keep_receipt.then_some(0)
        );
        assert_eq!(
            cache.len_for_lane_epoch(lane_epoch),
            usize::from(keep_receipt)
        );
        assert_eq!(
            log.receipt_for_duplicate(lane_epoch, 0, fingerprint)
                .unwrap()
                .is_some(),
            keep_receipt
        );
        let expected_sequences = cursor.highest_sequences();
        // A restart must retire both owners of the exclusive journal writer.
        drop(log);
        drop(cursor);
        let recovered = ReplayCursorStore::open(cursor_dir).unwrap();
        assert_eq!(recovered.highest_sequences(), expected_sequences);
        assert_eq!(
            recovered.highest_sequences().len(),
            usize::from(keep_receipt)
        );
    }
}

#[test]
fn receipt_pin_retirement_keeps_reversible_and_committed_pins_and_rechecks_replacements() {
    let spool = tempdir().unwrap();
    let request = bound_sample_request();
    let (pin, path, _) = stored_pin_intent_and_unpaired_record(spool.path(), &request, 0xD7);
    let selected = verified_pin_intent(&pin, &FIXTURE_COMMITMENT_DIGEST);
    let owner = request.owner.clone();
    let lane = request.lane_id;
    let epoch = request.epoch;
    let incarnation = Hash::prehashed([5; 32]);
    let policy = |current, grace, producers| {
        da_admission_policy(lane, incarnation, producers, current, grace)
    };
    // The catalog is absent. Even an unauthorized request can be restored while its
    // producer is still admitted by the policy, including during grace.
    let check = |policy, committed: Option<&DaPinIntent>| {
        let snapshot = DaIngestAdmissionSnapshot {
            policy,
            active_incarnations: BTreeMap::new(),
        };
        assert!(!snapshot.authorizes(&owner, lane, epoch));
        retired_da_receipt_error(
            &snapshot,
            spool.path(),
            Some(&selected),
            |ticket| {
                assert_eq!(ticket, &pin.storage_ticket);
                committed.cloned()
            },
            "refused".into(),
        )
    };
    for reversible in [
        None,
        Some(policy(epoch, None, vec![owner.clone()])),
        Some(policy(epoch, None, vec![])),
        Some(policy(epoch - 1, None, vec![owner.clone()])),
        Some(policy(epoch + 1, Some(epoch), vec![owner.clone()])),
    ] {
        assert_eq!(check(reversible, None), "refused");
        assert!(path.is_file());
    }
    // Grace for another producer cannot restore this one.
    let retired = policy(epoch + 1, Some(epoch), vec![BOB_ID.clone()]);
    assert_eq!(check(Some(retired.clone()), Some(&pin)), "refused");
    assert!(path.is_file());
    let replacement = signed_pin_intent(
        &request,
        pin.storage_ticket,
        pin.manifest_hash,
        Some("replacement".into()),
    );
    let bytes = to_bytes(&replacement).unwrap();
    fs::write(&path, &bytes).unwrap();
    let error = check(Some(retired.clone()), None);
    assert!(
        error.starts_with("refused; failed to release retired DA pin intent"),
        "{error}"
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::write(&path, to_bytes(&pin).unwrap()).unwrap();
    assert_eq!(check(Some(retired), Some(&replacement)), "refused");
    assert!(!path.exists());
}
/// A completed Core refusal of an offered candidate is never retried: the stored pin intent is
/// released and the producer gets 422. A retryable failure keeps the stored intent and answers
/// 503, and a slot that holds other bytes is never released (review finding 4).
#[tokio::test]
async fn a_completed_queue_refusal_releases_the_stored_pin_intent_and_a_retryable_one_keeps_it() {
    let spool = tempdir().expect("temp dir");
    let request = bound_sample_request();
    let storage_ticket = StorageTicketId::new([0xE1; 32]);
    let intent = signed_pin_intent(
        &request,
        storage_ticket,
        ManifestDigest::new([0xE2; 32]),
        None,
    );
    let fingerprint = ReplayFingerprint::from(*storage_ticket.as_bytes());
    let persist = || {
        persistence::persist_da_pin_intent(
            spool.path(),
            &verified_pin_intent(&intent, &FIXTURE_COMMITMENT_DIGEST),
            &FIXTURE_COMMITMENT_DIGEST,
            request.lane_id,
            request.epoch,
            request.sequence,
            &storage_ticket,
            &fingerprint,
        )
        .expect("persist pin intent")
        .expect("pin intent path")
    };
    let stored = || {
        persistence::load_da_pin_intent(
            spool.path(),
            request.lane_id,
            request.epoch,
            request.sequence,
            &storage_ticket,
            &fingerprint,
            &FIXTURE_COMMITMENT_DIGEST,
        )
    };
    let path = persist();
    // A record of another lane does not pair with the intent: Core's completed refusal.
    let unpaired = DaCommitmentRecord::new(
        LaneId::new(9),
        intent.epoch,
        intent.sequence,
        BlobDigest::new([0xE3; 32]),
        intent.manifest_hash,
        DaProofScheme::SorafsPorBlake3,
        BlobDigest::new([0xE4; 32]),
        None,
        iroha_data_model::da::commitment::RetentionClass::default(),
        storage_ticket,
        checked_signature(checked_fixture_ed25519_keypair(0xE5).private_key(), b"ack"),
    );
    let app = crate::mk_app_state_for_tests();
    let refusal = app
        .state
        .enqueue_da_proposal_candidate(&unpaired, &intent)
        .expect_err("an unpaired candidate is refused");
    assert!(iroha_core::da::is_refused_da_candidate(&refusal));
    let retryable = std::io::Error::new(ErrorKind::WouldBlock, "DA proposal queue is full");
    assert!(!iroha_core::da::is_refused_da_candidate(&retryable));
    let (status, _) = da_candidate_offer_failure(spool.path(), &intent, &retryable);
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        stored().expect("a retryable failure keeps the intent"),
        intent
    );
    let other = signed_pin_intent(
        &request,
        storage_ticket,
        intent.manifest_hash,
        Some("other/bytes".to_owned()),
    );
    assert_eq!(
        persistence::release_da_pin_intent(spool.path(), &other)
            .expect_err("a slot holding other bytes is kept")
            .kind(),
        ErrorKind::WouldBlock,
    );
    let (status, _) = da_candidate_offer_failure(spool.path(), &other, &refusal);
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(stored().unwrap(), intent);
    assert!(path.exists());
    let (status, message) = da_candidate_offer_failure(spool.path(), &intent, &refusal);
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{message}");
    assert_eq!(
        stored().expect_err("the refused intent is released").kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        persistence::release_da_pin_intent(spool.path(), &intent)
            .expect_err("a released slot is not released twice")
            .kind(),
        ErrorKind::NotFound,
    );
}

/// A stored pin intent of `request` in `spool`, its path, and a record Core refuses with it
/// (another lane, so the pair does not match).
fn stored_pin_intent_and_unpaired_record(
    spool: &Path,
    request: &DaIngestRequest,
    tag: u8,
) -> (DaPinIntent, PathBuf, DaCommitmentRecord) {
    let storage_ticket = StorageTicketId::new([tag; 32]);
    let intent = signed_pin_intent(
        request,
        storage_ticket,
        ManifestDigest::new([tag.wrapping_add(1); 32]),
        None,
    );
    let path = persistence::persist_da_pin_intent(
        spool,
        &verified_pin_intent(&intent, &FIXTURE_COMMITMENT_DIGEST),
        &FIXTURE_COMMITMENT_DIGEST,
        request.lane_id,
        request.epoch,
        request.sequence,
        &storage_ticket,
        &ReplayFingerprint::from(*storage_ticket.as_bytes()),
    )
    .expect("persist pin intent")
    .expect("pin intent path");
    let unpaired = DaCommitmentRecord::new(
        LaneId::new(9),
        intent.epoch,
        intent.sequence,
        BlobDigest::new([tag.wrapping_add(2); 32]),
        intent.manifest_hash,
        DaProofScheme::SorafsPorBlake3,
        BlobDigest::new([tag.wrapping_add(3); 32]),
        None,
        iroha_data_model::da::commitment::RetentionClass::default(),
        storage_ticket,
        checked_signature(checked_fixture_ed25519_keypair(0xE5).private_key(), b"ack"),
    );
    (intent, path, unpaired)
}
/// A refused candidate whose stored pin intent cannot be released is not reported released: it
/// answers 503 and keeps the intent, and a retry, refused again, releases it (second review of
/// B3, synchronized release).
#[cfg(unix)]
#[tokio::test]
async fn a_release_that_fails_is_not_reported_released_and_a_retry_releases_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let spool = tempdir().expect("temp dir");
    let request = bound_sample_request();
    let (intent, path, unpaired) =
        stored_pin_intent_and_unpaired_record(spool.path(), &request, 0xE6);
    let app = crate::mk_app_state_for_tests();
    let refusal = || {
        app.state
            .enqueue_da_proposal_candidate(&unpaired, &intent)
            .expect_err("an unpaired candidate is refused")
    };
    fs::set_permissions(spool.path(), fs::Permissions::from_mode(0o555)).unwrap();
    if fs::write(spool.path().join("probe"), b"").is_ok() {
        // A privileged user unlinks regardless of permissions; nothing to observe here.
        fs::set_permissions(spool.path(), fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let (status, message) = da_candidate_offer_failure(spool.path(), &intent, &refusal());
    fs::set_permissions(spool.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{message}");
    assert!(path.exists(), "the intent is still stored");
    let (status, message) = da_candidate_offer_failure(spool.path(), &intent, &refusal());
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{message}");
    assert!(!path.exists(), "the retry releases the intent");
}
/// Fresh-ingest selection releases a stored intent of another signed identity whose witness
/// sets fail its owner's rule, such as one stored before Torii applied that rule, so the
/// candidate replaces it; a stored intent the rule accepts still conflicts (second review of
/// B3, stored owner binding).
#[test]
fn selection_releases_a_stored_pin_its_owner_rule_refuses() {
    let spool = tempdir().expect("temp dir");
    let request = bound_sample_request();
    let storage_ticket = StorageTicketId::new([0xEC; 32]);
    let manifest_hash = ManifestDigest::new([0xED; 32]);
    let fingerprint = ReplayFingerprint::from(*storage_ticket.as_bytes());
    let candidate = signed_pin_intent(&request, storage_ticket, manifest_hash, None);
    let mut refused_by_owner = candidate.clone();
    refused_by_owner.pin_scope_authorization = hand_signed_pin_scope(
        candidate.pin_scope_authorization.scope.clone(),
        &FIXTURE_COMMITMENT_DIGEST,
        &checked_random_keypair_with_algorithm(Algorithm::MlDsa),
    );
    let owner_rule = |intent: &DaPinIntent| pin_intent_fails_owner_rule(intent, |_| true, |_| None);
    assert!(owner_rule(&refused_by_owner) && !owner_rule(&candidate));
    persistence::persist_da_pin_intent(
        spool.path(),
        &verified_pin_intent(&refused_by_owner, &FIXTURE_COMMITMENT_DIGEST),
        &FIXTURE_COMMITMENT_DIGEST,
        request.lane_id,
        request.epoch,
        request.sequence,
        &storage_ticket,
        &fingerprint,
    )
    .expect("persist the stored intent")
    .expect("stored intent path");
    let proof = verified_pin_intent(&candidate, &FIXTURE_COMMITMENT_DIGEST);
    let select = |owner_rule_refuses: &dyn Fn(&DaPinIntent) -> bool| {
        persistence::select_da_pin_intent_for_persistence(
            spool.path(),
            &proof,
            &FIXTURE_COMMITMENT_DIGEST,
            request.lane_id,
            request.epoch,
            request.sequence,
            &storage_ticket,
            &fingerprint,
            owner_rule_refuses,
        )
    };
    assert_eq!(
        select(&|_| false)
            .expect_err("a stored intent the owner's rule accepts conflicts")
            .kind(),
        ErrorKind::AlreadyExists
    );
    let count = iroha_data_model::da::ingest::da_witness_verification_count;
    // Only the scope signer uses ML-DSA. Simulate the missing verifier before
    // submitting either witness set, including in the undecidable case.
    persistence::MISSING_STORED_VERIFIER.set(Some(Algorithm::MlDsa));
    let before = count();
    let error = select(&|_| false).expect_err("no owner verdict and a missing verifier");
    assert!(persistence::witness_implementation_unavailable(&error).is_some());
    assert_eq!(count(), before);
    assert_eq!(
        select(&owner_rule)
            .expect("the refused stored intent is released")
            .intent(),
        &candidate
    );
    assert_eq!(count(), before, "owner refusal precedes both witness sets");
    persistence::MISSING_STORED_VERIFIER.set(None);
    assert_eq!(
        persistence::load_da_pin_intent(
            spool.path(),
            request.lane_id,
            request.epoch,
            request.sequence,
            &storage_ticket,
            &fingerprint,
            &FIXTURE_COMMITMENT_DIGEST,
        )
        .expect_err("the refused intent is released and nothing is stored yet")
        .kind(),
        ErrorKind::NotFound
    );
}
/// Owner recovery compares the bytes originally read under the slot lock.
/// A changed frame must be considered again even if its decoded fields agree.
#[test]
fn owner_refusal_releases_the_original_frame_and_rechecks_a_replacement() {
    let spool = tempdir().unwrap();
    let request = bound_sample_request();
    let (intent, path, _) = stored_pin_intent_and_unpaired_record(spool.path(), &request, 0xE7);
    let original = fs::read(&path).unwrap();
    let fixed =
        norito::encode_canonical_with_layout(&intent, norito::core::WireLayout::Fixed).unwrap();
    assert_ne!(original, fixed);
    assert_eq!(
        norito::decode_from_bytes::<DaPinIntent>(&fixed).unwrap(),
        intent
    );
    let load = |refuses: &dyn Fn(&DaPinIntent) -> bool| {
        persistence::load_verified_da_pin_intent(
            spool.path(),
            intent.lane_id,
            intent.epoch,
            intent.sequence,
            &intent.storage_ticket,
            &ReplayFingerprint::from(*intent.storage_ticket.as_bytes()),
            &FIXTURE_COMMITMENT_DIGEST,
            refuses,
        )
    };
    let replaced = load(&|_| {
        fs::write(&path, &fixed).unwrap();
        true
    });
    assert_eq!(
        replaced
            .expect_err("the replacement needs a fresh lookup")
            .kind(),
        ErrorKind::WouldBlock,
    );
    assert_eq!(fs::read(&path).unwrap(), fixed);
    assert!(load(&|_| true).unwrap().is_none());
    assert!(!path.exists());
    fs::write(&path, &fixed).unwrap();
    let verified = load(&|_| false)
        .expect("load replacement frame")
        .expect("both witness sets verify");
    assert_eq!(verified.intent(), &intent);
    assert_eq!(verified.commitment_digest(), &FIXTURE_COMMITMENT_DIGEST);
    assert!(
        keep_stored_pin_intent(spool.path(), verified, |_| true)
            .unwrap()
            .is_none()
    );
    assert!(!path.exists());
}

/// A release compares and unlinks under its slot's lock, which every writer of the slot takes,
/// so it never unlinks bytes a writer installed after its comparison (second review of B3,
/// synchronized release).
#[test]
fn a_release_compares_and_unlinks_under_its_slot_lock() {
    let spool = tempdir().expect("temp dir");
    let request = bound_sample_request();
    let (intent, path, _) = stored_pin_intent_and_unpaired_record(spool.path(), &request, 0xEA);
    let slot = persistence::lock_da_pin_intent_slot(&path);
    let released = std::thread::scope(|scope| {
        let releaser = scope.spawn(|| persistence::release_da_pin_intent(spool.path(), &intent));
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !releaser.is_finished(),
            "the release waits for the slot's lock"
        );
        assert!(path.exists());
        drop(slot);
        releaser.join().expect("release thread")
    });
    released.expect("release the stored intent");
    assert!(!path.exists());
}
#[test]
fn a_missing_witness_implementation_defers_instead_of_refusing() {
    // Every Torii build has every crypto backend, so no request reaches these projections
    // from real bytes; they are checked on the errors the verifiers return.
    let missing = iroha_crypto::UnsupportedImplementation {
        algorithm: Algorithm::Gost3410_2012_256ParamSetA,
        operation: iroha_crypto::CryptoOperation::VerifySignature,
    };
    let refused = (StatusCode::UNAUTHORIZED, "refused");
    assert_eq!(
        da_witness_failure(
            &iroha_crypto::Error::UnsupportedImplementation(missing),
            refused,
            "unavailable",
        ),
        (StatusCode::SERVICE_UNAVAILABLE, "unavailable")
    );
    for error in [
        iroha_crypto::Error::BadSignature,
        iroha_crypto::Error::Parse(iroha_crypto::error::ParseError::Invalid(
            "non-canonical witness".to_owned(),
        )),
    ] {
        assert_eq!(da_witness_failure(&error, refused, "unavailable"), refused);
    }

    let unavailable = std::io::Error::new(ErrorKind::Unsupported, missing);
    assert_eq!(
        pin_intent_failure_status(&unavailable, StatusCode::CONFLICT),
        StatusCode::SERVICE_UNAVAILABLE
    );
    let conflict = std::io::Error::new(ErrorKind::AlreadyExists, "different signed identity");
    assert_eq!(
        pin_intent_failure_status(&conflict, StatusCode::CONFLICT),
        StatusCode::CONFLICT
    );
    let platform = std::io::Error::new(ErrorKind::Unsupported, "no O_NOFOLLOW here");
    assert_eq!(
        pin_intent_failure_status(&platform, StatusCode::INTERNAL_SERVER_ERROR),
        StatusCode::INTERNAL_SERVER_ERROR
    );

    assert!(matches!(
        selected_duplicate_pin_intent_failure(std::io::Error::new(
            ErrorKind::Unsupported,
            missing
        )),
        DuplicateDaArtifactsError::Client(StatusCode::SERVICE_UNAVAILABLE, message)
            if message.contains(&missing.to_string())
    ));
    assert!(matches!(
        selected_duplicate_pin_intent_failure(conflict),
        DuplicateDaArtifactsError::Conflict(_)
    ));
    assert!(matches!(
        selected_duplicate_pin_intent_failure(platform),
        DuplicateDaArtifactsError::Internal(_)
    ));
}
#[test]
fn compute_da_manifest_artifacts_authenticates_before_lane_lookup() {
    let spool = tempdir().expect("DA assignment spool");
    let nexus = nexus_with_scheme(LaneId::new(1), DaProofScheme::SorafsPorBlake3);
    let replication_policy = DaReplicationPolicy::default();
    let rent_policy = DaRentPolicyV1::default();
    let operator = checked_fixture_ed25519_keypair(0x51);
    let mut invalid_signature_valid_lane = sample_request();
    invalid_signature_valid_lane.sequence += 1;
    let mut invalid_signature_unknown_lane = invalid_signature_valid_lane.clone();
    invalid_signature_unknown_lane.lane_id = LaneId::new(99);
    let compute_error = |request: &DaIngestRequest| {
        compute_da_manifest_artifacts(
            request,
            &nexus,
            1,
            None,
            None,
            &replication_policy,
            &rent_policy,
            spool.path(),
            &operator,
            None,
        )
        .err()
        .expect("request must be rejected")
    };
    let valid_lane_error = compute_error(&invalid_signature_valid_lane);
    let unknown_lane_error = compute_error(&invalid_signature_unknown_lane);
    assert_eq!(
        unknown_lane_error, valid_lane_error,
        "an invalid signature must not reveal whether its lane is active"
    );
    assert_eq!(unknown_lane_error.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        unknown_lane_error.1,
        "DA ingest request signatures are invalid"
    );
    let keypair = checked_fixture_keypair(vec![0x42; 32], Algorithm::Ed25519);
    invalid_signature_unknown_lane.signatures[0].signature = checked_signature(
        keypair.private_key(),
        &invalid_signature_unknown_lane.signing_digest(),
    );
    let authenticated_error = compute_error(&invalid_signature_unknown_lane);
    assert_eq!(authenticated_error.0, StatusCode::BAD_REQUEST);
    assert!(authenticated_error.1.contains("active lane catalog"));
}
fn lane_catalog_with_lanes(lanes: Vec<ModelLaneConfig>) -> LaneCatalog {
    let max_lane = lanes
        .iter()
        .map(|lane| lane.id.as_u32())
        .max()
        .unwrap_or_default();
    LaneCatalog::new(
        NonZeroU32::new(max_lane.saturating_add(1)).expect("lane count"),
        lanes,
    )
    .expect("lane catalog")
}
fn nexus_with_catalog(lane_catalog: LaneCatalog) -> ConfigNexus {
    let dataspace_catalog = DataSpaceCatalog::new(
        lane_catalog
            .lanes()
            .iter()
            .map(|lane| lane.dataspace_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|id| DataSpaceMetadata {
                id,
                alias: format!("ds-{}", id.as_u64()),
                description: None,
                fault_tolerance: 1,
            })
            .collect(),
    )
    .expect("dataspace catalog");
    ConfigNexus {
        lane_config: ConfigLaneConfig::from_catalog(&lane_catalog),
        lane_catalog,
        dataspace_catalog,
        ..Default::default()
    }
}
fn nexus_with_scheme(lane_id: LaneId, scheme: DaProofScheme) -> ConfigNexus {
    let lane = ModelLaneConfig {
        id: lane_id,
        dataspace_id: DataSpaceId::new(u64::from(lane_id.as_u32())),
        alias: format!("lane-{}", lane_id.as_u32()),
        proof_scheme: scheme,
        ..ModelLaneConfig::default()
    };
    nexus_with_catalog(lane_catalog_with_lanes(vec![lane]))
}
#[test]
fn validate_request_accepts_well_formed_payload() {
    let request = sample_request();
    let canonical = normalize_payload(&request).expect("normalize payload");
    assert!(validate_request(&request, canonical.as_slice()).is_ok());
}
#[test]
fn validate_request_rejects_non_power_two_chunks() {
    let mut request = sample_request();
    request.chunk_size = 1_500;
    let canonical = normalize_payload(&request).expect("normalize payload");
    let err = match validate_request(&request, canonical.as_slice()) {
        Ok(()) => panic!("expected validation to reject non power-of-two chunk size"),
        Err(err) => err,
    };
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
}
#[test]
fn validate_request_rejects_unbounded_erasure_work_before_allocation() {
    let canonical = sample_request().payload;
    let mut request = sample_request();
    request.erasure_profile.data_shards = MAX_DATA_SHARDS + 1;
    assert_eq!(
        validate_request(&request, &canonical)
            .expect_err("excess data shards must reject")
            .0,
        StatusCode::BAD_REQUEST
    );
    let mut request = sample_request();
    request.erasure_profile.parity_shards = MAX_PARITY_SHARDS + 1;
    assert_eq!(
        validate_request(&request, &canonical)
            .expect_err("excess parity shards must reject")
            .0,
        StatusCode::BAD_REQUEST
    );
    let mut request = sample_request();
    request.erasure_profile.row_parity_stripes = MAX_ROW_PARITY_STRIPES + 1;
    assert_eq!(
        validate_request(&request, &canonical)
            .expect_err("excess row parity must reject")
            .0,
        StatusCode::BAD_REQUEST
    );
    let mut request = sample_request();
    request.total_size = MAX_CANONICAL_PAYLOAD_BYTES;
    request.chunk_size = MAX_CHUNK_SIZE_BYTES;
    request.erasure_profile.data_shards = 1;
    request.erasure_profile.parity_shards = MAX_PARITY_SHARDS;
    request.erasure_profile.row_parity_stripes = 0;
    let err = validate_request_shape(&request)
        .expect_err("multiplicative parity output must be rejected before allocation");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(err.1.contains("generated-parity budget"));
    let mut request = sample_request();
    request.total_size = MAX_CANONICAL_PAYLOAD_BYTES;
    request.chunk_size = MAX_CHUNK_SIZE_BYTES;
    request.erasure_profile.data_shards = 2;
    // Keep generated parity below its cap so this fixture reaches the distinct
    // retained workspace bound: 72 MiB generated, 164 MiB workspace.
    request.erasure_profile.parity_shards = 2;
    request.erasure_profile.row_parity_stripes = 1;
    let err = validate_request_shape(&request)
        .expect_err("retained row-parity matrix must fit the workspace budget");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(err.1.contains("RS16 workspace budget"));
}
#[test]
fn validate_request_rejects_excess_source_chunks_and_row_work() {
    let mut request = sample_request();
    request.total_size =
        u64::try_from(MAX_DATA_CHUNKS + 1).unwrap() * u64::from(request.chunk_size);
    let err = validate_request_shape(&request).expect_err("excess source chunks must be rejected");
    assert_eq!(err.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(err.1.contains("source-chunk limit"));
    let mut request = sample_request();
    request.erasure_profile.data_shards = 1;
    request.erasure_profile.row_parity_stripes = 1;
    request.total_size =
        u64::try_from(MAX_ROW_PARITY_SOURCE_STRIPES + 1).unwrap() * u64::from(request.chunk_size);
    let err = validate_request_shape(&request)
        .expect_err("cross-stripe parity source count must be bounded");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(err.1.contains("source-stripe computation limit"));
}
#[test]
fn a_paid_fragment_cannot_consist_of_thousands_of_tiny_shards() {
    let mut request = sample_request();
    request.chunk_size = 1 << 10;
    request.total_size = 1 << 20;
    request.erasure_profile.data_shards = 5;
    request.erasure_profile.parity_shards = 64;
    let err = validate_request_shape(&request).expect_err("each shard is a synced file");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(err.1.contains("1024 shard limit"), "{}", err.1);
    // The same media in shards of an ordinary size, and other DA classes, are not affected.
    request.chunk_size = 256 << 10;
    validate_request_shape(&request).unwrap();
    request.chunk_size = 1 << 10;
    request.blob_class = BlobClass::NexusLaneSidecar;
    validate_request_shape(&request).unwrap();
    // Exactly at the limit: 512 data shards in 128 stripes with 4 parity shards each.
    request.blob_class = BlobClass::TaikaiSegment;
    request.total_size = 512 << 10;
    request.erasure_profile.data_shards = 4;
    request.erasure_profile.parity_shards = 4;
    validate_request_shape(&request).unwrap();
    request.total_size += 1;
    assert!(validate_request_shape(&request).is_err());
}
#[test]
fn validate_request_rejects_terminal_sequence() {
    let mut request = sample_request();
    request.sequence = u64::MAX;
    let err = validate_request_shape(&request)
        .expect_err("a terminal sequence must not poison the replay window");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(err.1.contains("monotonic successor"));
}
#[test]
fn normalize_payload_rejects_claimed_decompression_bomb_before_decoding() {
    let mut request = sample_request();
    request.compression = Compression::Gzip;
    request.payload = vec![0x00];
    request.total_size = MAX_CANONICAL_PAYLOAD_BYTES + 1;
    let err = normalize_payload(&request)
        .expect_err("oversized decompressed length must reject before decoding");
    assert_eq!(err.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(err.1.contains("64 MiB"));
}
fn fingerprint_for_request(request: &DaIngestRequest) -> ReplayFingerprint {
    let canonical = normalize_payload(request).expect("normalize payload");
    let chunk_store = build_chunk_store(request, canonical.as_slice());
    let rent_policy = DaRentPolicyV1::default();
    resolve_manifest(
        request,
        &chunk_store,
        canonical.as_slice(),
        &request.metadata,
        &request.retention_policy,
        0,
        &rent_policy,
    )
    .expect("manifest")
    .fingerprint
}
#[test]
fn fingerprint_changes_with_client_blob_id() {
    let request = sample_request();
    let mut other = request.clone();
    other.client_blob_id = BlobDigest::from_hash(blake3::hash(b"different"));
    assert_ne!(
        fingerprint_for_request(&request),
        fingerprint_for_request(&other)
    );
}
#[test]
fn fingerprint_ignores_manifest_storage_ticket_and_timestamp() {
    let mut request = sample_request();
    request.blob_class = BlobClass::NexusLaneSidecar;
    let canonical = normalize_payload(&request)
        .expect("normalize payload")
        .into_vec();
    let chunk_store = build_chunk_store(&request, canonical.as_slice());
    let rent_policy = DaRentPolicyV1::default();
    let baseline_manifest = resolve_manifest(
        &request,
        &chunk_store,
        canonical.as_slice(),
        &request.metadata,
        &request.retention_policy,
        7,
        &rent_policy,
    )
    .expect("manifest");
    request.norito_manifest =
        Some(to_bytes(&baseline_manifest.manifest).expect("encode baseline manifest"));
    let baseline = resolve_manifest(
        &request,
        &chunk_store,
        canonical.as_slice(),
        &request.metadata,
        &request.retention_policy,
        7,
        &rent_policy,
    )
    .expect("manifest with provided bytes");
    let mut tampered = baseline.manifest.clone();
    tampered.storage_ticket = StorageTicketId::new([0xAB; 32]);
    tampered.issued_at_unix = 123_456;
    request.norito_manifest = Some(to_bytes(&tampered).expect("encode manifest"));
    let manifest = resolve_manifest(
        &request,
        &chunk_store,
        canonical.as_slice(),
        &request.metadata,
        &request.retention_policy,
        7,
        &rent_policy,
    )
    .expect("manifest with provided bytes");
    assert_eq!(baseline.fingerprint, manifest.fingerprint);
    assert_eq!(manifest.manifest.issued_at_unix, 7);
}

#[test]
fn supplied_taikai_manifest_is_stable_across_server_queue_times() {
    let (mut request, mut supplied) = taikai_manifest_fixture();
    let canonical = normalize_payload(&request)
        .expect("normalize payload")
        .into_vec();
    let chunk_store = build_chunk_store(&request, canonical.as_slice());
    let rent_policy = DaRentPolicyV1::default();
    let manifest_metadata = supplied.manifest.metadata.clone();
    supplied.manifest.issued_at_unix = 1_701_000_123;
    let supplied_bytes = to_bytes(&supplied.manifest).expect("encode caller-supplied manifest");
    let supplied_hash = BlobDigest::from_hash(blake3_hash(&supplied_bytes));
    request.norito_manifest = Some(supplied_bytes.clone());

    let first = resolve_manifest(
        &request,
        &chunk_store,
        canonical.as_slice(),
        &manifest_metadata,
        &request.retention_policy,
        1_701_000_200,
        &rent_policy,
    )
    .expect("resolve supplied manifest at first queue time");
    let second = resolve_manifest(
        &request,
        &chunk_store,
        canonical.as_slice(),
        &manifest_metadata,
        &request.retention_policy,
        1_701_000_900,
        &rent_policy,
    )
    .expect("resolve supplied manifest at later queue time");

    assert_eq!(first.manifest.issued_at_unix, 1_701_000_123);
    assert_eq!(first.manifest, supplied.manifest);
    assert_eq!(first.encoded, supplied_bytes);
    assert_eq!(first.manifest_hash, supplied_hash);
    assert_eq!(first.manifest, second.manifest);
    assert_eq!(first.encoded, second.encoded);
    assert_eq!(first.manifest_hash, second.manifest_hash);
    assert_eq!(first.fingerprint, second.fingerprint);
    assert_eq!(first.storage_ticket, second.storage_ticket);
}

#[test]
fn supplied_taikai_manifest_rejects_zero_issued_at() {
    let (mut request, mut supplied) = taikai_manifest_fixture();
    let canonical = normalize_payload(&request)
        .expect("normalize payload")
        .into_vec();
    let chunk_store = build_chunk_store(&request, canonical.as_slice());
    let rent_policy = DaRentPolicyV1::default();
    let manifest_metadata = supplied.manifest.metadata.clone();
    supplied.manifest.issued_at_unix = 0;
    request.norito_manifest =
        Some(to_bytes(&supplied.manifest).expect("encode zero-time manifest"));

    let err = resolve_manifest(
        &request,
        &chunk_store,
        canonical.as_slice(),
        &manifest_metadata,
        &request.retention_policy,
        1_701_000_200,
        &rent_policy,
    )
    .expect_err("zero caller-supplied Taikai issued_at_unix must reject");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(
        err.1.contains("issued_at_unix must be greater than zero"),
        "unexpected zero issued_at_unix error: {}",
        err.1
    );
}

#[test]
fn supplied_taikai_manifest_rejects_a_future_issue_time() {
    let (mut request, mut supplied) = taikai_manifest_fixture();
    let canonical = normalize_payload(&request)
        .expect("normalize payload")
        .into_vec();
    let chunk_store = build_chunk_store(&request, canonical.as_slice());
    let manifest_metadata = supplied.manifest.metadata.clone();
    let queued_at = 1_701_000_200;
    let mut resolve = |issued_at_unix| {
        supplied.manifest.issued_at_unix = issued_at_unix;
        request.norito_manifest = Some(to_bytes(&supplied.manifest).expect("encode manifest"));
        resolve_manifest(
            &request,
            &chunk_store,
            canonical.as_slice(),
            &manifest_metadata,
            &request.retention_policy,
            queued_at,
            &DaRentPolicyV1::default(),
        )
    };
    resolve(queued_at + ISSUANCE_CLOCK_SKEW_SECS).expect("a slightly fast clock is accepted");
    for issued_at_unix in [queued_at + ISSUANCE_CLOCK_SKEW_SECS + 1, u64::MAX] {
        let error = resolve(issued_at_unix).expect_err("a future issue time must reject");
        assert_eq!(error.0, StatusCode::TOO_EARLY);
        assert!(error.1.contains("in the future"), "{}", error.1);
    }
}

#[test]
fn taikai_ssm_requires_caller_supplied_manifest_in_compute_path() {
    let spool = tempdir().expect("assignment spool");
    let mut request = sample_request();
    request.metadata = taikai_metadata();
    request.metadata.items.push(MetadataEntry::new(
        taikai::META_TAIKAI_SSM,
        b"signed-manifest-placeholder".to_vec(),
        MetadataVisibility::Public,
    ));
    let keypair = checked_fixture_keypair(vec![0x42; 32], Algorithm::Ed25519);
    let digest = request.signing_digest();
    request.signatures[0].signature = checked_signature(keypair.private_key(), &digest);
    let nexus = nexus_with_scheme(request.lane_id, DaProofScheme::SorafsPorBlake3);

    let err = compute_da_manifest_artifacts(
        &request,
        &nexus,
        1,
        None,
        None,
        &DaReplicationPolicy::default(),
        &DaRentPolicyV1::default(),
        spool.path(),
        &keypair,
        None,
    )
    .err()
    .expect("Taikai SSM without caller-supplied manifest must reject");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(
        err.1
            .contains("require a caller-supplied `norito_manifest`"),
        "unexpected missing manifest error: {}",
        err.1
    );
}

#[test]
fn taikai_cache_hint_is_rejected_in_compute_path() {
    let mut request = sample_request();
    request.metadata = taikai_metadata();
    request.metadata.items.push(MetadataEntry::new(
        RETIRED_TAIKAI_CACHE_HINT_KEY,
        b"stale-cache-hint".to_vec(),
        MetadataVisibility::Public,
    ));
    let keypair = checked_fixture_keypair(vec![0x42; 32], Algorithm::Ed25519);
    let digest = request.signing_digest();
    request.signatures[0].signature = checked_signature(keypair.private_key(), &digest);
    let nexus = nexus_with_scheme(request.lane_id, DaProofScheme::SorafsPorBlake3);

    let err = compute_da_manifest_artifacts(
        &request,
        &nexus,
        1,
        None,
        None,
        &DaReplicationPolicy::default(),
        &DaRentPolicyV1::default(),
        Path::new(""),
        &keypair,
        None,
    )
    .err()
    .expect("retired Taikai cache hint must reject");

    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(
        err.1.contains("`taikai.cache_hint` is not accepted in V1"),
        "unexpected retired cache-hint error: {}",
        err.1
    );
}

#[test]
fn lane_proof_scheme_rejects_stale_geometry_only_lane() {
    let stale_lane = LaneId::new(3);
    let authoritative_catalog = lane_catalog_with_lanes(vec![ModelLaneConfig::default()]);
    let stale_geometry_catalog = lane_catalog_with_lanes(vec![
        ModelLaneConfig::default(),
        ModelLaneConfig {
            id: stale_lane,
            dataspace_id: DataSpaceId::UNIVERSAL,
            alias: "stale-ingest".to_owned(),
            proof_scheme: DaProofScheme::SorafsPorBlake3,
            ..ModelLaneConfig::default()
        },
    ]);
    let mut nexus = nexus_with_catalog(authoritative_catalog);
    nexus.lane_config = ConfigLaneConfig::from_catalog(&stale_geometry_catalog);
    assert!(
        nexus.lane_config.entry(stale_lane).is_some(),
        "test must seed derived geometry for the removed lane"
    );
    let err = lane_proof_scheme(&nexus, stale_lane, 1)
        .expect_err("stale geometry-only lane must not resolve a proof scheme");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(err.1.contains("active lane catalog"));
}
#[test]
fn lane_proof_scheme_rejects_future_created_autoscale_lane_before_committed_height() {
    let lane_id = LaneId::new(1);
    let mut elastic_lane = ModelLaneConfig {
        id: lane_id,
        dataspace_id: DataSpaceId::UNIVERSAL,
        alias: "elastic-lane-1".to_owned(),
        proof_scheme: DaProofScheme::SorafsPorBlake3,
        ..ModelLaneConfig::default()
    };
    elastic_lane.metadata.insert(
        iroha_data_model::nexus::AUTOSCALE_META_MANAGED.to_owned(),
        "true".to_owned(),
    );
    elastic_lane.metadata.insert(
        iroha_data_model::nexus::AUTOSCALE_META_CREATED_HEIGHT.to_owned(),
        "7".to_owned(),
    );
    let keys = (0xa1_u8..=0xa4)
        .map(|seed| checked_fixture_keypair(vec![seed; 32], Algorithm::BlsNormal))
        .collect::<Vec<_>>();
    crate::test_utils::pin_autoscale_lane_committee_for_test(&mut elastic_lane, &keys);
    let mut nexus = nexus_with_catalog(lane_catalog_with_lanes(vec![
        ModelLaneConfig::default(),
        elastic_lane,
    ]));
    nexus.autoscale.enabled = true;
    nexus.autoscale.min_lane_id = NonZeroU32::new(1).expect("non-zero min lanes");
    nexus.autoscale.max_lane_id_exclusive = NonZeroU32::new(3).expect("non-zero max lanes");
    let err = lane_proof_scheme(&nexus, lane_id, 6)
        .expect_err("future-created autoscale lane must not resolve before creation height");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(err.1.contains("active lane catalog"));
    let scheme = lane_proof_scheme(&nexus, lane_id, 7)
        .expect("autoscale lane should resolve at creation height");
    assert_eq!(scheme, DaProofScheme::SorafsPorBlake3);
}
#[test]
fn taikai_envelope_generation_requires_metadata() {
    let request = sample_request();
    let canonical = normalize_payload(&request).expect("normalize payload");
    let chunk_store = build_chunk_store(&request, canonical.as_slice());
    let metadata = request.metadata.clone();
    let rent_policy = DaRentPolicyV1::default();
    let manifest = resolve_manifest(
        &request,
        &chunk_store,
        canonical.as_slice(),
        &metadata,
        &request.retention_policy,
        0,
        &rent_policy,
    )
    .expect("manifest");
    let err =
        match taikai_ingest::build_envelope(&manifest, &chunk_store, canonical.as_slice(), None) {
            Ok(_) => panic!("missing metadata must error"),
            Err(err) => err,
        };
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
}

fn taikai_envelope_error_with_metadata_value(key: &str, value: &[u8]) -> (StatusCode, String) {
    let mut request = sample_request();
    request.metadata = taikai_metadata();
    request
        .metadata
        .items
        .iter_mut()
        .find(|entry| entry.key == key)
        .expect("Taikai fixture metadata entry")
        .value = value.to_vec();
    let canonical = normalize_payload(&request).expect("normalize payload");
    let chunk_store = build_chunk_store(&request, canonical.as_slice());
    let metadata = request.metadata.clone();
    let manifest = resolve_manifest(
        &request,
        &chunk_store,
        canonical.as_slice(),
        &metadata,
        &request.retention_policy,
        1,
        &DaRentPolicyV1::default(),
    )
    .expect("manifest");
    match taikai_ingest::build_envelope(&manifest, &chunk_store, canonical.as_slice(), None) {
        Ok(_) => panic!("zero-valued `{key}` metadata must fail"),
        Err(err) => err,
    }
}

#[test]
fn taikai_envelope_generation_rejects_zero_bitrate() {
    let err = taikai_envelope_error_with_metadata_value(taikai::META_TAIKAI_TRACK_BITRATE, b"0");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(err.1.contains("must be greater than zero"));
}

#[test]
fn taikai_envelope_generation_rejects_zero_duration() {
    let err = taikai_envelope_error_with_metadata_value(taikai::META_TAIKAI_SEGMENT_DURATION, b"0");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(err.1.contains("must be greater than zero"));
}

#[test]
fn taikai_envelope_generation_computes_pointers() {
    let mut request = sample_request();
    request.metadata = taikai_metadata();
    let canonical = normalize_payload(&request).expect("normalize payload");
    let chunk_store = build_chunk_store(&request, canonical.as_slice());
    let metadata = request.metadata.clone();
    let rent_policy = DaRentPolicyV1::default();
    let manifest = resolve_manifest(
        &request,
        &chunk_store,
        canonical.as_slice(),
        &metadata,
        &request.retention_policy,
        1,
        &rent_policy,
    )
    .expect("manifest");
    let artifacts =
        taikai_ingest::build_envelope(&manifest, &chunk_store, canonical.as_slice(), None)
            .expect("taikai envelope");
    let envelope: TaikaiSegmentEnvelopeV1 =
        norito::decode_from_bytes(&artifacts.envelope_bytes).expect("decode framed envelope");
    assert_eq!(
        artifacts.envelope_bytes,
        to_bytes(&envelope).expect("re-encode framed envelope")
    );
    assert_eq!(
        envelope.event_id.as_name(),
        &Name::from_str("global-keynote").unwrap()
    );
    assert_eq!(envelope.segment_sequence, 42);
    assert_eq!(
        envelope.ingest.chunk_count,
        u32::try_from(chunk_store.chunks().len()).expect("fixture chunk count fits u32")
    );
    assert!(envelope.ingest.car.cid_multibase.starts_with('b'));
    let indexes: TaikaiEnvelopeIndexes =
        norito::json::from_slice(&artifacts.indexes_json).expect("decode indexes");
    assert_eq!(indexes.time_key.event_id, envelope.event_id);
    assert_eq!(
        indexes.cid_key.cid_multibase,
        envelope.ingest.car.cid_multibase
    );
}
#[test]
fn taikai_envelope_calls_chunking_observer() {
    let mut request = sample_request();
    request.metadata = taikai_metadata();
    let canonical = normalize_payload(&request).expect("normalize payload");
    let chunk_store = build_chunk_store(&request, canonical.as_slice());
    let metadata = request.metadata.clone();
    let rent_policy = DaRentPolicyV1::default();
    let manifest = resolve_manifest(
        &request,
        &chunk_store,
        canonical.as_slice(),
        &metadata,
        &request.retention_policy,
        1,
        &rent_policy,
    )
    .expect("manifest");
    let called = Cell::new(0u32);
    let observer = |_: Duration| {
        called.set(called.get() + 1);
    };
    taikai_ingest::build_envelope(
        &manifest,
        &chunk_store,
        canonical.as_slice(),
        Some(&observer),
    )
    .expect("envelope");
    assert_eq!(called.get(), 1);
}
#[test]
fn taikai_artifacts_persist_idempotent() {
    let dir = tempdir().expect("tempdir");
    let lane_id = LaneId::new(3);
    let epoch = 7;
    let sequence = 11;
    let storage_ticket = StorageTicketId::new([0x11; 32]);
    let fingerprint = ReplayFingerprint::from_hash(blake3::hash(b"fingerprint"));
    let envelope_path = taikai_ingest::persist_envelope(
        dir.path(),
        lane_id,
        epoch,
        sequence,
        &storage_ticket,
        &fingerprint,
        b"envelope",
    )
    .expect("persist envelope")
    .expect("path");
    assert!(envelope_path.exists());
    let index_path = taikai_ingest::persist_indexes(
        dir.path(),
        lane_id,
        epoch,
        sequence,
        &storage_ticket,
        &fingerprint,
        b"indexes",
    )
    .expect("persist indexes")
    .expect("path");
    assert!(index_path.exists());
    let trm_path = taikai_ingest::persist_trm(
        dir.path(),
        lane_id,
        epoch,
        sequence,
        &storage_ticket,
        &fingerprint,
        b"trm",
    )
    .expect("persist trm")
    .expect("path");
    assert!(trm_path.exists());
    let ssm_path = taikai_ingest::persist_ssm(
        dir.path(),
        lane_id,
        epoch,
        sequence,
        &storage_ticket,
        &fingerprint,
        b"ssm",
    )
    .expect("persist ssm")
    .expect("path");
    assert!(ssm_path.exists());
    let envelope_second = taikai_ingest::persist_envelope(
        dir.path(),
        lane_id,
        epoch,
        sequence,
        &storage_ticket,
        &fingerprint,
        b"envelope",
    )
    .expect("persist envelope second")
    .expect("path");
    assert_eq!(envelope_path, envelope_second);
    let index_second = taikai_ingest::persist_indexes(
        dir.path(),
        lane_id,
        epoch,
        sequence,
        &storage_ticket,
        &fingerprint,
        b"indexes",
    )
    .expect("persist indexes second")
    .expect("path");
    assert_eq!(index_path, index_second);
    let ssm_second = taikai_ingest::persist_ssm(
        dir.path(),
        lane_id,
        epoch,
        sequence,
        &storage_ticket,
        &fingerprint,
        b"ssm",
    )
    .expect("persist ssm second")
    .expect("path");
    assert_eq!(ssm_path, ssm_second);
    let trm_second = taikai_ingest::persist_trm(
        dir.path(),
        lane_id,
        epoch,
        sequence,
        &storage_ticket,
        &fingerprint,
        b"trm",
    )
    .expect("persist trm second")
    .expect("path");
    assert_eq!(trm_path, trm_second);
    let ready_path = taikai_ingest::persist_anchor_ready(
        dir.path(),
        lane_id,
        epoch,
        sequence,
        &storage_ticket,
        &fingerprint,
        true,
    )
    .expect("persist readiness marker")
    .expect("readiness path");
    assert_eq!(
        fs::read(&ready_path).expect("read readiness"),
        b"window-v1\n"
    );
    let err = taikai_ingest::persist_anchor_ready(
        dir.path(),
        lane_id,
        epoch,
        sequence,
        &storage_ticket,
        &fingerprint,
        false,
    )
    .expect_err("a published checkpoint cannot turn into a fragment");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    let err = taikai_ingest::persist_envelope(
        dir.path(),
        lane_id,
        epoch,
        sequence,
        &storage_ticket,
        &fingerprint,
        b"other",
    )
    .expect_err("mismatched envelope bytes must fail");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
}
#[test]
fn taikai_anchor_readiness_does_not_recreate_retired_sources() {
    let dir = tempdir().expect("tempdir");
    let path = taikai_ingest::persist_anchor_ready(
        dir.path(),
        LaneId::new(3),
        7,
        11,
        &StorageTicketId::new([0x11; 32]),
        &ReplayFingerprint::from_hash(blake3::hash(b"fingerprint")),
        false,
    )
    .expect("missing source is an idempotent no-op");
    assert!(path.is_none());
}
#[cfg(unix)]
#[test]
fn taikai_artifact_persistence_rejects_spool_dir_symlink() {
    use std::os::unix::fs::symlink;
    let dir = tempdir().expect("tempdir");
    let target = dir.path().join("taikai-write-target");
    fs::create_dir(&target).expect("create Taikai target directory");
    let spool_link = dir.path().join(TAIKAI_SPOOL_SUBDIR);
    symlink(&target, &spool_link).expect("create Taikai spool symlink");
    let lane_id = LaneId::new(3);
    let storage_ticket = StorageTicketId::new([0x11; 32]);
    let fingerprint = ReplayFingerprint::from_hash(blake3::hash(b"fingerprint"));
    let err = taikai_ingest::persist_envelope(
        dir.path(),
        lane_id,
        7,
        11,
        &storage_ticket,
        &fingerprint,
        b"envelope",
    )
    .expect_err("symlinked Taikai spool root must reject artifact persistence");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        err.to_string().contains("Taikai spool directory"),
        "unexpected Taikai spool error: {err}"
    );
    assert!(
        fs::symlink_metadata(&spool_link)
            .expect("inspect Taikai spool symlink")
            .file_type()
            .is_symlink(),
        "failed persistence should leave Taikai spool symlink visible"
    );
    assert_eq!(
        fs::read_dir(&target)
            .expect("read Taikai target directory")
            .count(),
        0,
        "symlink target must not receive Taikai artifacts"
    );
}
#[test]
fn taikai_artifact_persistence_converges_under_same_process_writers() {
    let dir = tempdir().expect("tempdir");
    let spool_dir = dir.path().to_path_buf();
    let lane_id = LaneId::new(3);
    let epoch = 7;
    let sequence = 11;
    let storage_ticket = StorageTicketId::new([0x11; 32]);
    let fingerprint = ReplayFingerprint::from_hash(blake3::hash(b"fingerprint"));
    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::with_capacity(4);
    // Start every barrier participant before waiting for any worker.
    for _ in 0..4 {
        let spool_dir = spool_dir.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            taikai_ingest::persist_envelope(
                &spool_dir,
                lane_id,
                epoch,
                sequence,
                &storage_ticket,
                &fingerprint,
                b"envelope",
            )
            .expect("concurrent Taikai artifact persist")
            .expect("artifact path")
        }));
    }
    let paths: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("writer thread"))
        .collect();
    let first = paths.first().expect("at least one writer");
    assert!(paths.iter().all(|path| path == first));
    assert_eq!(fs::read(first).expect("read Taikai envelope"), b"envelope");
    assert!(
        temp_artifact_names(&dir.path().join(TAIKAI_SPOOL_SUBDIR)).is_empty(),
        "concurrent Taikai install should not leave temp artifacts"
    );
}
#[test]
fn concurrent_taikai_writers_accept_only_the_winning_bytes() {
    // Each group has the same length. Every writer of the winner must
    // converge, while the other group must be refused without overwriting.
    const WRITERS: usize = 8;
    let dir = tempdir().expect("spool");
    let ticket = StorageTicketId::new([0x11; 32]);
    let fingerprint = ReplayFingerprint::from_hash(blake3::hash(b"fingerprint"));
    for sequence in 0..16 {
        let barrier = Barrier::new(WRITERS);
        std::thread::scope(|scope| {
            let start = &barrier;
            let spool = dir.path();
            let ticket = &ticket;
            let fingerprint = &fingerprint;
            // Start every barrier participant before joining any of them.
            let writers = std::array::from_fn::<_, WRITERS, _>(|worker| {
                scope.spawn(move || {
                    let bytes = if worker % 2 == 0 {
                        b"original"
                    } else {
                        b"modified"
                    };
                    start.wait();
                    let result = taikai_ingest::persist_envelope(
                        spool,
                        LaneId::new(3),
                        7,
                        sequence,
                        ticket,
                        fingerprint,
                        bytes,
                    );
                    (bytes, result)
                })
            });
            let outcomes = writers.map(|worker| worker.join().unwrap());
            assert_eq!(
                outcomes.iter().filter(|(_, result)| result.is_ok()).count(),
                WRITERS / 2
            );
            let target = outcomes
                .iter()
                .find_map(|(_, result)| result.as_ref().ok()?.as_ref())
                .expect("one writer installed the artifact");
            let installed = fs::read(target).unwrap();
            for (bytes, result) in &outcomes {
                if installed.as_slice() == *bytes {
                    assert_eq!(result.as_ref().unwrap().as_ref(), Some(target));
                } else {
                    let error = result.as_ref().unwrap_err();
                    assert_eq!(error.kind(), ErrorKind::InvalidData);
                    assert!(error.to_string().contains("different bytes"), "{error}");
                }
            }
        });
    }
    assert!(temp_artifact_names(&dir.path().join(TAIKAI_SPOOL_SUBDIR)).is_empty());
}

#[path = "tests/artifact_persistence.rs"]
mod artifact_persistence;
#[path = "tests/taikai_anchor_and_lineage.rs"]
mod taikai_anchor_and_lineage;
#[path = "tests/taikai_validation.rs"]
mod taikai_validation;
use artifact_persistence::{ManifestResolutionFixture, resolved_manifest_fixture};
#[path = "tests/receipt_journal_and_duplicates.rs"]
mod receipt_journal_and_duplicates;
use receipt_journal_and_duplicates::{
    open_receipt_log, receipt_fingerprint, receipt_spool_path, temp_artifact_names,
    test_fingerprint, test_receipt,
};
#[path = "tests/replay_manifest_and_metrics.rs"]
mod replay_manifest_and_metrics;
use replay_manifest_and_metrics::{
    ManifestFixtureContext, assert_replay_cursor_sequences, format_base_id,
    sample_manifest_context_for, zero_sequence_manifest_context_for,
};
use taikai_validation::taikai_ssm_validation_fixture;

#[tokio::test]
async fn ingest_response_binary_body_advertises_exact_current_owner() {
    assert_eq!(
        <DaIngestResponse as norito::NoritoSchema>::nominal_name(),
        "iroha_torii::da::ingest::DaIngestResponse"
    );
    let value = DaIngestResponse {
        status: "pending_pin_authorization",
        duplicate: false,
        receipt: None,
        pin_scope: None,
    };
    let expected = norito::to_bytes(&value).expect("encode response frame");
    assert_eq!(
        &expected[6..22],
        &norito::schema::identity::frame_hash::<DaIngestResponse>()
    );
    let response = utils::respond_with_format(&(value), ResponseFormat::Norito);
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .expect("read response body");
    assert_eq!(body.as_ref(), expected.as_slice());
}

#[test]
fn da_ingest_openapi_matches_signed_request_and_receipt_json() {
    fn assert_fields(schema: &Value, wire: &Value) {
        let keys = wire
            .as_object()
            .expect("Norito object")
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let properties = schema["properties"]
            .as_object()
            .expect("properties")
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let required = schema["required"]
            .as_array()
            .expect("required")
            .iter()
            .map(|v| v.as_str().expect("field"))
            .collect::<BTreeSet<_>>();
        assert_eq!(properties, keys);
        assert_eq!(required, keys);
        assert_eq!(schema["additionalProperties"].as_bool(), Some(false));
    }
    let schemas = &crate::openapi::compiled_spec()["components"]["schemas"];
    let request = sample_request();
    let wire = json::to_value(&request).expect("encode signed request");
    let request_schema = &schemas["DaIngestRequest"];
    assert_fields(request_schema, &wire);
    assert_fields(&schemas["DaErasureProfile"], &wire["erasure_profile"]);
    assert_fields(&schemas["DaMetadataEntry"], &wire["metadata"]["items"][0]);
    assert_fields(&schemas["DaControllerWitnessV1"], &wire["signatures"][0]);
    let properties = &request_schema["properties"];
    for field in ["signatures", "pin_scope_signatures"] {
        assert_eq!(
            properties[field]["items"]["$ref"].as_str(),
            Some("#/components/schemas/DaControllerWitnessV1")
        );
    }
    assert_eq!(properties["signatures"]["minItems"].as_u64(), Some(1));
    assert!(properties["pin_scope_signatures"].get("minItems").is_none());
    assert!(wire["pin_scope_signatures"].as_array().unwrap().is_empty());
    assert_eq!(
        wire["payload"].as_str(),
        Some(BASE64.encode(&request.payload).as_str())
    );
    assert!(wire["norito_manifest"].is_null());
    assert_eq!(
        properties["norito_manifest"]["type"],
        norito::json!(["string", "null"])
    );
    let signer = checked_fixture_ed25519_keypair(0x42);
    let receipt = test_receipt(&signer, request.lane_id, request.epoch, request.sequence, 7);
    let commitment_digest = receipt
        .commitment_record(request.sequence, DaProofScheme::SorafsPorBlake3)
        .pin_scope_digest();
    let scope =
        build_da_pin_scope(&request, receipt.storage_ticket, receipt.manifest_hash).expect("scope");
    let response = DaIngestResponse {
        status: "pending_pin_authorization",
        duplicate: false,
        receipt: Some(receipt),
        pin_scope: Some(DaPinScopeProposalV1::new(scope, commitment_digest)),
    };
    let wire = json::to_value(&response).expect("encode prepared response");
    let response_schema = &schemas["DaIngestResponse"];
    assert_fields(response_schema, &wire);
    assert_fields(&schemas["DaIngestReceipt"], &wire["receipt"]);
    assert_fields(
        &schemas["DaStripeLayout"],
        &wire["receipt"]["stripe_layout"],
    );
    assert_fields(&schemas["DaRentQuote"], &wire["receipt"]["rent_quote"]);
    assert_fields(&schemas["DaPinScopeProposalV1"], &wire["pin_scope"]);
    let result = &response_schema["properties"];
    assert_eq!(
        result["status"]["enum"],
        norito::json!(["pending_pin_authorization", "accepted", "published"])
    );
    assert_eq!(
        result["receipt"]["$ref"].as_str(),
        Some("#/components/schemas/DaIngestReceipt")
    );
    assert_eq!(
        result["pin_scope"]["$ref"].as_str(),
        Some("#/components/schemas/DaPinScopeProposalV1")
    );
    assert!(wire["pin_scope"]["alias"].is_null());
    assert!(wire["pin_scope"]["commitment_digest"].is_array());
    let receipt = &schemas["DaIngestReceipt"]["properties"];
    let pdp = wire["receipt"]["pdp_commitment"]
        .as_str()
        .expect("present commitment");
    assert_eq!(BASE64.decode(pdp).unwrap(), [7]);
    assert_eq!(
        receipt["pdp_commitment"]["contentEncoding"].as_str(),
        Some("base64")
    );
    assert_eq!(
        receipt["operator_signature"]["allOf"][0]["$ref"].as_str(),
        Some("#/components/schemas/CanonicalSignature")
    );
    for field in [
        "client_blob_id",
        "blob_hash",
        "chunk_root",
        "manifest_hash",
        "storage_ticket",
    ] {
        assert_eq!(
            receipt[field]["$ref"].as_str(),
            Some("#/components/schemas/DaDigest32")
        );
        assert_eq!(wire["receipt"][field][0].as_array().unwrap().len(), 32);
    }
}

#[test]
fn da_ingest_openapi_binds_direct_and_multipart_finish_representations() {
    let paths = &crate::openapi::compiled_spec()["paths"];
    let direct = &paths["/v1/da/ingest"]["post"];
    let parts = &paths["/v1/da/ingest/parts"]["post"];
    for operation in [direct, parts] {
        let content = operation["requestBody"]["content"].as_object().unwrap();
        assert_eq!(content.len(), 1);
        assert!(content.contains_key("application/json"));
    }
    let request = &direct["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(
        request["$ref"].as_str(),
        Some("#/components/schemas/DaIngestRequest")
    );
    assert_eq!(
        request["properties"]["payload"]["minLength"].as_u64(),
        Some(4)
    );
    let fields = &parts["requestBody"]["content"]["application/json"]["schema"]["properties"];
    let upload = &fields["upload"];
    assert!(
        upload["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field.as_str() == Some("stream_transaction"))
    );
    let transaction = &upload["properties"]["stream_transaction"]["oneOf"];
    assert_eq!(
        transaction[0]["$ref"].as_str(),
        Some("#/components/schemas/DaIrohaHash")
    );
    assert_eq!(transaction[1]["type"].as_str(), Some("null"));
    let actions = &fields["action"]["oneOf"];
    let finish = actions
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["properties"]["kind"]["const"].as_str() == Some("Finish"))
        .expect("Finish");
    let metadata = &finish["properties"]["value"];
    assert_eq!(metadata["$ref"], request["$ref"]);
    assert_eq!(
        metadata["properties"]["payload"]["const"].as_str(),
        Some("")
    );
    let response = &direct["responses"]["202"];
    assert_eq!(response, &parts["responses"]["202"]);
    let content = &response["content"];
    assert_eq!(content.as_object().unwrap().len(), 2);
    assert_eq!(
        content["application/json"]["schema"]["$ref"].as_str(),
        Some("#/components/schemas/DaIngestResponse")
    );
    let binary = &content[utils::NORITO_MIME_TYPE]["schema"];
    assert_eq!(binary["format"].as_str(), Some("binary"));
    assert_eq!(
        binary["x-iroha-norito-schema"].as_str(),
        Some(<DaIngestResponse as norito::NoritoSchema>::nominal_name().as_str())
    );
    let header = &response["headers"]["Sora-PDP-Commitment"];
    assert_eq!(header["required"].as_bool(), Some(true));
    assert_eq!(header["schema"]["contentEncoding"].as_str(), Some("base64"));
}
