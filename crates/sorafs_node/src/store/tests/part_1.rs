use std::{
    fs,
    io::{self, Cursor, Read},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use blake3;
use sorafs_car::{CarPlanError, CarWriter, FileEntry, compute_chunk_plan_digest_sha3};
use sorafs_manifest::{DagCodecId, ManifestBuilder, PinPolicy};
use tempfile::TempDir;

use super::*;

// Keep one target-gated assertion for every ABI branch. Overlapping branches
// fail with duplicate definitions; missing branches fail to resolve the flag.
#[cfg(all(
    target_os = "linux",
    any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "m68k",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    )
))]
#[test]
fn linux_directory_open_flags_match_low_flag_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x8000);
    assert_eq!(platform_directory_only_flag(), 0x4000);
}

#[cfg(all(
    target_os = "linux",
    not(any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "m68k",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    ))
))]
#[test]
fn linux_directory_open_flags_match_generic_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x20000);
    assert_eq!(platform_directory_only_flag(), 0x10000);
}

#[cfg(all(
    target_os = "android",
    any(target_arch = "aarch64", target_arch = "arm")
))]
#[test]
fn android_arm_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x8000);
    assert_eq!(platform_directory_only_flag(), 0x4000);
}

#[cfg(all(
    target_os = "android",
    any(target_arch = "x86", target_arch = "x86_64")
))]
#[test]
fn android_x86_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x20000);
    assert_eq!(platform_directory_only_flag(), 0x10000);
}

#[cfg(all(target_os = "android", target_arch = "riscv64"))]
#[test]
fn android_riscv64_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x400000);
    assert_eq!(platform_directory_only_flag(), 0x200000);
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "riscv32", target_arch = "riscv64")
))]
#[test]
fn linux_riscv_directory_open_flags_remain_generic_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x20000);
    assert_eq!(platform_directory_only_flag(), 0x10000);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x2000_0000);
    assert_eq!(platform_directory_only_flag(), 0x0010_0000);
}

#[cfg(target_os = "ios")]
#[test]
fn ios_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x100);
    assert_eq!(platform_directory_only_flag(), 0x0010_0000);
}

#[cfg(target_os = "freebsd")]
#[test]
fn freebsd_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x100);
    assert_eq!(platform_directory_only_flag(), 0x0002_0000);
}

#[cfg(target_os = "dragonfly")]
#[test]
fn dragonfly_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x100);
    assert_eq!(platform_directory_only_flag(), 0x0800_0000);
}

#[cfg(target_os = "openbsd")]
#[test]
fn openbsd_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x100);
    assert_eq!(platform_directory_only_flag(), 0x0002_0000);
}

#[cfg(target_os = "netbsd")]
#[test]
fn netbsd_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x100);
    assert_eq!(platform_directory_only_flag(), 0x0020_0000);
}

fn temp_config(temp_dir: &TempDir) -> StorageConfig {
    let temp_path = temp_dir.path().canonicalize().expect("canonical tempdir");
    StorageConfig::builder()
        .enabled(true)
        .data_dir(temp_path.join("storage"))
        .build()
}

fn temp_config_with_pdp_limit(temp_dir: &TempDir, limit: u64) -> StorageConfig {
    let temp_path = temp_dir.path().canonicalize().expect("canonical tempdir");
    StorageConfig::builder()
        .enabled(true)
        .data_dir(temp_path.join("storage"))
        .pdp_tree_memory_limit_bytes(iroha_config::base::util::Bytes(limit))
        .build()
}

fn canonical_temp_path(temp_dir: &TempDir) -> PathBuf {
    temp_dir.path().canonicalize().expect("canonical tempdir")
}

fn assert_corrupt_storage_state(config: StorageConfig) {
    assert!(matches!(
        StorageBackend::new(config),
        Err(StorageError::CorruptStorageState { .. })
    ));
}

fn atomic_temp_leftovers(parent: &Path, read_context: &'static str) -> Vec<fs::DirEntry> {
    fs::read_dir(parent)
        .expect(read_context)
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("index.norito.tmp.")
        })
        .collect()
}

fn single_file_plan(bytes: &[u8]) -> Result<CarBuildPlan, CarPlanError> {
    CarBuildPlan::single_file(bytes)
}

fn manifest_builder_for_plan(payload: &[u8], plan: &CarBuildPlan) -> ManifestBuilder {
    let heap_limit = plan
        .validate()
        .expect("valid manifest fixture plan")
        .estimated_ingest_heap_bytes()
        .max(1);
    let mut chunk_store = ChunkStore::with_profile_and_heap_limit(plan.chunk_profile, heap_limit)
        .expect("bounded manifest fixture chunk store");
    chunk_store
        .ingest_plan(payload, plan)
        .expect("manifest fixture payload matches plan");
    let car_stats = CarWriter::new(plan, payload)
        .expect("prepare canonical fixture CAR")
        .write_to(io::sink())
        .expect("compute canonical fixture CAR");
    ManifestBuilder::new()
        .root_cid(
            car_stats
                .root_cids
                .first()
                .cloned()
                .expect("fixture CAR root"),
        )
        .dag_codec(DagCodecId(car_stats.dag_codec))
        .chunking_from_profile(
            plan.chunk_profile,
            sorafs_manifest::BLAKE3_256_MULTIHASH_CODE,
        )
        .chunk_digest_sha3_256(compute_chunk_plan_digest_sha3(&plan.chunks))
        .por_root(*chunk_store.por_tree().root())
        .content_length(plan.content_length)
        .car_digest(*car_stats.car_archive_digest.as_bytes())
        .car_size(car_stats.car_size)
}

fn empty_file_plan() -> CarBuildPlan {
    let plan = CarBuildPlan {
        chunk_profile: ChunkProfile::DEFAULT,
        payload_digest: blake3::hash(&[]),
        content_length: 0,
        chunks: Vec::new(),
        files: vec![FilePlan {
            path: Vec::new(),
            first_chunk: 0,
            chunk_count: 0,
            size: 0,
        }],
    };
    plan.validate().expect("canonical empty plan");
    plan
}

fn test_manifest(payload: &[u8], plan: &CarBuildPlan, fixture_id_byte: u8) -> ManifestV1 {
    manifest_builder_for_plan(payload, plan)
        .add_metadata("test.fixture_id", fixture_id_byte.to_string())
        .pin_policy(PinPolicy::default())
        .build()
        .expect("manifest")
}

fn ingest_test_payload(
    temp_dir: &TempDir,
    payload: &[u8],
    root_byte: u8,
) -> (StorageConfig, StorageBackend, String) {
    let config = temp_config(temp_dir);
    let backend = StorageBackend::new(config.clone()).expect("backend init");
    let plan = single_file_plan(payload).expect("plan");
    let manifest = test_manifest(payload, &plan, root_byte);
    let mut reader = payload;
    let manifest_id = backend
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest");
    (config, backend, manifest_id)
}

fn ingest_default_payload(
    temp_dir: &TempDir,
    payload: &[u8],
) -> (
    StorageConfig,
    StorageBackend,
    CarBuildPlan,
    ManifestV1,
    String,
) {
    let config = temp_config(temp_dir);
    let backend = StorageBackend::new(config.clone()).expect("backend init");
    let plan = single_file_plan(payload).expect("plan");
    let manifest = manifest_builder_for_plan(payload, &plan)
        .pin_policy(PinPolicy::default())
        .build()
        .expect("manifest");
    let mut reader = payload;
    let manifest_id = backend
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest");
    (config, backend, plan, manifest, manifest_id)
}

fn rewrite_manifest_record(
    backend: &StorageBackend,
    manifest_id: &str,
    mutate: impl FnOnce(&mut StoredManifestRecord),
) {
    let metadata_path = backend
        .manifests_dir
        .join(manifest_id)
        .join(METADATA_FILE_NAME);
    let bytes = fs::read(&metadata_path).expect("read manifest metadata");
    let mut record: StoredManifestRecord =
        norito::decode_from_bytes(&bytes).expect("decode manifest metadata");
    mutate(&mut record);
    fs::write(
        &metadata_path,
        norito::to_bytes(&record).expect("encode manifest metadata"),
    )
    .expect("rewrite manifest metadata");
}

fn rewrite_manifest_index(backend: &StorageBackend, mutate: impl FnOnce(&mut ManifestIndex)) {
    let bytes = fs::read(&backend.index_path).expect("read manifest index");
    let mut index: ManifestIndex =
        norito::decode_from_bytes(&bytes).expect("decode manifest index");
    mutate(&mut index);
    fs::write(
        &backend.index_path,
        norito::to_bytes(&index).expect("encode manifest index"),
    )
    .expect("rewrite manifest index");
}

fn first_pdp_sample() -> Vec<PdpSampleV1> {
    vec![PdpSampleV1 {
        segment_index: 0,
        hot_leaf_indices: vec![0],
    }]
}

fn replace_with_empty_index(config: &StorageConfig) {
    let index_path = config.data_dir().join("index.norito");
    let bytes = norito::to_bytes(&ManifestIndex::default()).expect("encode empty index");
    write_atomic(&index_path, &bytes).expect("replace storage index");
}

struct GatedReader {
    bytes: Cursor<Vec<u8>>,
    entered: Option<mpsc::Sender<()>>,
    release: mpsc::Receiver<()>,
    fail_after_release: bool,
}

impl Read for GatedReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if let Some(entered) = self.entered.take() {
            entered
                .send(())
                .map_err(|_| io::Error::other("test gate receiver dropped"))?;
            self.release
                .recv()
                .map_err(|_| io::Error::other("test gate sender dropped"))?;
            if self.fail_after_release {
                return Err(io::Error::other("injected ingest reader failure"));
            }
        }
        self.bytes.read(buffer)
    }
}

fn assert_staging_empty(backend: &StorageBackend) {
    let staging_root = backend.root_dir().join(INGEST_STAGING_DIR_NAME);
    if staging_root.exists() {
        assert!(
            fs::read_dir(&staging_root)
                .expect("read staging root")
                .next()
                .is_none(),
            "ingest staging root must not retain attempt directories"
        );
    }
}

fn assert_chunk_read_paths_reject_io(
    backend: &StorageBackend,
    manifest_id: &str,
    digest: &[u8; 32],
    payload_len: usize,
) {
    assert!(matches!(
        backend.read_chunk(manifest_id, digest),
        Err(StorageError::ChunkStore(ChunkStoreError::Io(_)))
    ));
    assert!(matches!(
        backend.read_payload_range(manifest_id, 0, payload_len),
        Err(StorageError::ChunkStore(ChunkStoreError::Io(_)))
    ));
}

#[test]
fn storage_directory_has_single_process_owner() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let config = temp_config(&temp_dir);
    let owner = StorageBackend::new(config.clone()).expect("acquire storage ownership");

    assert!(matches!(
        StorageBackend::new(config.clone()),
        Err(StorageError::StorageDirectoryInUse { .. })
    ));

    drop(owner);
    StorageBackend::new(config).expect("storage ownership releases on drop");
}

#[cfg(unix)]
#[test]
fn storage_lock_rejects_symlink() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let config = temp_config(&temp_dir);
    fs::create_dir_all(config.data_dir()).expect("create storage root");
    let target = temp_dir.path().join("lock-target");
    fs::write(&target, b"must remain untouched").expect("write lock target");
    std::os::unix::fs::symlink(&target, config.data_dir().join(STORAGE_LOCK_FILE_NAME))
        .expect("create storage lock symlink");

    assert!(matches!(
        StorageBackend::new(config),
        Err(StorageError::Io(_))
    ));
    assert_eq!(
        fs::read(&target).expect("read lock target"),
        b"must remain untouched"
    );
}

#[cfg(unix)]
#[test]
fn storage_lock_rejects_hard_link() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let config = temp_config(&temp_dir);
    fs::create_dir_all(config.data_dir()).expect("create storage root");
    let target = temp_dir.path().join("lock-target");
    fs::write(&target, b"must remain untouched").expect("write lock target");
    fs::hard_link(&target, config.data_dir().join(STORAGE_LOCK_FILE_NAME))
        .expect("create storage lock hard link");

    assert_corrupt_storage_state(config);
    assert_eq!(
        fs::read(&target).expect("read target"),
        b"must remain untouched"
    );
}

#[test]
fn startup_rolls_back_uncommitted_gc_move() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"GC transaction rollback payload";
    let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xA3);
    let manifest_dir = backend.manifests_dir.join(&manifest_id);
    let trash_root = backend.root_dir.join(GC_TRASH_DIR_NAME);
    let trash_path = trash_root.join(format!("{manifest_id}-999-1"));
    drop(backend);

    fs::create_dir_all(&trash_root).expect("create GC transaction root");
    fs::rename(&manifest_dir, &trash_path).expect("simulate pre-index GC move");

    let recovered = StorageBackend::new(config).expect("recover pre-index GC transaction");
    assert!(recovered.manifest(&manifest_id).is_some());
    assert!(manifest_dir.is_dir());
    assert!(!trash_path.exists());
}

#[test]
fn startup_finishes_committed_gc_move() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"GC transaction completion payload";
    let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xA4);
    let manifest_dir = backend.manifests_dir.join(&manifest_id);
    let trash_root = backend.root_dir.join(GC_TRASH_DIR_NAME);
    let trash_path = trash_root.join(format!("{manifest_id}-999-2"));
    drop(backend);

    fs::create_dir_all(&trash_root).expect("create GC transaction root");
    fs::rename(&manifest_dir, &trash_path).expect("simulate committed GC move");
    replace_with_empty_index(&config);

    let recovered = StorageBackend::new(config).expect("finish committed GC transaction");
    assert_eq!(recovered.manifest_count(), 0);
    assert!(!manifest_dir.exists());
    assert!(!trash_path.exists());
}

#[test]
fn startup_rejects_duplicate_live_and_gc_transaction_data() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"ambiguous duplicate GC transaction payload";
    let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xA6);
    let manifest_dir = backend.manifests_dir.join(&manifest_id);
    let trash_path = backend
        .root_dir
        .join(GC_TRASH_DIR_NAME)
        .join(format!("{manifest_id}-999-4"));
    drop(backend);
    fs::create_dir_all(&trash_path).expect("create duplicate GC transaction directory");

    assert_corrupt_storage_state(config);
    assert!(manifest_dir.is_dir());
    assert!(trash_path.is_dir());
}

#[test]
fn startup_removes_unindexed_ingest_commit() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"unindexed ingest transaction payload";
    let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xA5);
    let manifest_dir = backend.manifests_dir.join(&manifest_id);
    drop(backend);
    replace_with_empty_index(&config);

    let recovered = StorageBackend::new(config).expect("remove unindexed manifest");
    assert_eq!(recovered.manifest_count(), 0);
    assert!(!manifest_dir.exists());
}

#[test]
fn startup_cleans_stale_ingest_staging_directory() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let config = temp_config(&temp_dir);
    let backend = StorageBackend::new(config.clone()).expect("backend init");
    let staging_path = backend
        .root_dir
        .join(INGEST_STAGING_DIR_NAME)
        .join(format!("{}-999-3", "a".repeat(64)));
    drop(backend);
    fs::create_dir_all(&staging_path).expect("create stale staging directory");
    fs::write(staging_path.join("partial"), b"partial").expect("write staged fragment");

    StorageBackend::new(config).expect("clean stale staging transaction");
    assert!(!staging_path.exists());
}

#[test]
fn startup_rejects_unknown_transaction_entries() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let config = temp_config(&temp_dir);
    let backend = StorageBackend::new(config.clone()).expect("backend init");
    let invalid_path = backend
        .root_dir
        .join(INGEST_STAGING_DIR_NAME)
        .join("unknown");
    drop(backend);
    fs::create_dir_all(&invalid_path).expect("create invalid transaction entry");

    assert_corrupt_storage_state(config);
}

#[cfg(target_pointer_width = "64")]
#[test]
fn persistent_layout_conversion_rejects_truncation() {
    let oversized = usize::try_from(u64::from(u32::MAX) + 1).expect("64-bit usize");
    assert!(matches!(
        persistent_u32("test", oversized),
        Err(StorageError::LayoutValueTooLarge {
            field: "test",
            value,
            max
        }) if value == oversized && max == u64::from(u32::MAX)
    ));
}

#[test]
fn concurrent_same_manifest_ingest_has_single_owner() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let config = temp_config(&temp_dir);
    let backend = Arc::new(StorageBackend::new(config.clone()).expect("backend init"));
    let payload = vec![0xA5; 32 * 1024];
    let plan = single_file_plan(&payload).expect("plan");
    let manifest = test_manifest(&payload, &plan, 0xA1);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    let worker_backend = Arc::clone(&backend);
    let worker_manifest = manifest.clone();
    let worker_plan = plan.clone();
    let worker_payload = payload.clone();
    let worker = thread::spawn(move || {
        let mut reader = GatedReader {
            bytes: Cursor::new(worker_payload),
            entered: Some(entered_tx),
            release: release_rx,
            fail_after_release: false,
        };
        worker_backend.ingest_manifest(&worker_manifest, &worker_plan, &mut reader)
    });

    entered_rx.recv().expect("worker reached read gate");
    let mut competing_reader = payload.as_slice();
    assert!(matches!(
        backend.ingest_manifest(&manifest, &plan, &mut competing_reader),
        Err(StorageError::ManifestExists { .. })
    ));
    release_tx.send(()).expect("release worker");
    let manifest_id = worker.join().expect("worker join").expect("worker ingest");

    assert_eq!(backend.manifest_count(), 1);
    assert_eq!(backend.total_bytes(), plan.content_length);
    assert!(backend.manifest(&manifest_id).is_some());
    assert_staging_empty(&backend);

    drop(backend);
    let reloaded = StorageBackend::new(config).expect("reload backend");
    assert_eq!(reloaded.manifest_count(), 1);
    assert_eq!(reloaded.total_bytes(), plan.content_length);
}

#[test]
fn failed_ingest_releases_reservation_without_deleting_retry() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let backend = Arc::new(StorageBackend::new(temp_config(&temp_dir)).expect("backend init"));
    let payload = vec![0x5A; 32 * 1024];
    let plan = single_file_plan(&payload).expect("plan");
    let manifest = test_manifest(&payload, &plan, 0xA2);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    let worker_backend = Arc::clone(&backend);
    let worker_manifest = manifest.clone();
    let worker_plan = plan.clone();
    let worker_payload = payload.clone();
    let worker = thread::spawn(move || {
        let mut reader = GatedReader {
            bytes: Cursor::new(worker_payload),
            entered: Some(entered_tx),
            release: release_rx,
            fail_after_release: true,
        };
        worker_backend.ingest_manifest(&worker_manifest, &worker_plan, &mut reader)
    });

    entered_rx.recv().expect("worker reached read gate");
    let mut competing_reader = payload.as_slice();
    assert!(matches!(
        backend.ingest_manifest(&manifest, &plan, &mut competing_reader),
        Err(StorageError::ManifestExists { .. })
    ));
    release_tx.send(()).expect("release worker");
    assert!(worker.join().expect("worker join").is_err());
    assert_eq!(backend.manifest_count(), 0);
    assert_eq!(backend.total_bytes(), 0);
    assert_staging_empty(&backend);

    let mut retry_reader = payload.as_slice();
    let manifest_id = backend
        .ingest_manifest(&manifest, &plan, &mut retry_reader)
        .expect("retry succeeds after failed owner");
    assert!(backend.manifest(&manifest_id).is_some());
    assert_eq!(backend.total_bytes(), plan.content_length);
    assert_staging_empty(&backend);
}

#[test]
fn ingest_manifest_persists_metadata_and_chunks() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"Hello deterministic SoraFS!";
    let (_config, backend, plan, manifest, manifest_id) =
        ingest_default_payload(&temp_dir, payload);

    assert_eq!(backend.manifest_count(), 1);
    assert_eq!(backend.total_bytes(), plan.content_length);

    let manifest_digest = manifest.digest().expect("manifest digest");
    let manifest_digest_hex = hex::encode(manifest_digest.as_bytes());
    assert_eq!(manifest_id, manifest_digest_hex);
    assert_eq!(manifest_id.len(), 64, "manifest id must be 64 hex chars");
    let stored = backend.manifest(&manifest_id).expect("manifest stored");
    assert_eq!(stored.chunk_count(), plan.chunks.len());
    assert_eq!(stored.content_length(), plan.content_length);
    let expected_digest: [u8; 32] = *manifest_digest.as_bytes();
    assert_eq!(stored.manifest_digest(), &expected_digest);
    assert_eq!(stored.manifest_id(), manifest_digest_hex);

    for (index, chunk) in plan.chunks.iter().enumerate() {
        let record = stored.chunk(index).expect("chunk metadata");
        assert_eq!(record.offset, chunk.offset);
        assert_eq!(record.length, chunk.length);
        assert_eq!(record.digest, chunk.digest);
        assert!(record.path.exists(), "chunk file must exist on disk");
    }

    let por_tree = stored.por_tree();
    assert_eq!(por_tree.payload_len(), plan.content_length);
    assert_eq!(por_tree.chunks().len(), plan.chunks.len());
}

#[test]
fn ingest_rejects_manifest_por_root_mismatch_without_publication() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
    let payload = b"manifest PoR commitments must bind the provider payload";
    let plan = single_file_plan(payload).expect("plan");
    let mut manifest = test_manifest(payload, &plan, 0x91);
    manifest.por_root[0] ^= 0x80;
    let manifest_id = hex::encode(
        manifest
            .digest()
            .expect("mismatched manifest digest")
            .as_bytes(),
    );

    let mut reader = payload.as_slice();
    let error = backend
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect_err("mismatched PoR commitment must fail closed");

    assert!(matches!(&error, StorageError::PorRootMismatch));
    assert_eq!(
        error.to_string(),
        "provider PoR root does not match the manifest commitment"
    );
    assert_eq!(backend.manifest_count(), 0);
    assert_eq!(backend.total_bytes(), 0);
    assert_eq!(backend.pdp_tree_memory_bytes(), 0);
    assert_eq!(backend.reserved_pdp_tree_memory_bytes(), 0);
    assert!(backend.manifest(&manifest_id).is_none());
    assert!(!backend.manifests_dir.join(manifest_id).exists());
    assert!(
        fs::read_dir(&backend.manifests_dir)
            .expect("read manifests directory")
            .next()
            .is_none(),
        "a rejected manifest must not publish a manifest directory"
    );
    let state = backend.state.read().expect("storage state");
    assert!(state.index.entries.is_empty());
    assert!(state.inflight_manifests.is_empty());
    assert_eq!(state.reserved_bytes, 0);
    drop(state);
    assert_staging_empty(&backend);
}

#[test]
fn ingest_rejects_raw_and_carv1_payload_digests_without_publication() {
    let payload = b"manifest archive digest domains must remain nontrivially distinct";
    let plan = single_file_plan(payload).expect("plan");
    let canonical_manifest = test_manifest(payload, &plan, 0x92);
    let car_stats = CarWriter::new(&plan, payload)
        .expect("prepare canonical CAR")
        .write_to(io::sink())
        .expect("compute canonical CAR");
    let raw_payload_digest = *plan.payload_digest.as_bytes();
    let car_payload_digest = *car_stats.car_payload_digest.as_bytes();

    assert_eq!(
        canonical_manifest.car_digest,
        *car_stats.car_archive_digest.as_bytes()
    );
    assert_ne!(raw_payload_digest, car_payload_digest);
    assert_ne!(raw_payload_digest, canonical_manifest.car_digest);
    assert_ne!(car_payload_digest, canonical_manifest.car_digest);

    for (label, rejected_digest) in [
        ("raw-payload", raw_payload_digest),
        ("carv1-payload-section", car_payload_digest),
    ] {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let mut manifest = canonical_manifest.clone();
        manifest.car_digest = rejected_digest;
        let manifest_id = hex::encode(
            manifest
                .digest()
                .expect("rejected manifest digest")
                .as_bytes(),
        );
        let mut reader = payload.as_slice();

        let error = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect_err("non-archive manifest digest must fail closed");

        assert!(
            matches!(&error, StorageError::ManifestCarArchiveDigestMismatch),
            "{label} digest produced unexpected error: {error}"
        );
        assert_eq!(backend.manifest_count(), 0);
        assert_eq!(backend.total_bytes(), 0);
        assert!(backend.manifest(&manifest_id).is_none());
        assert!(!backend.manifests_dir.join(manifest_id).exists());
        assert_staging_empty(&backend);
    }
}

#[test]
fn ingest_rejects_every_archive_binding_mismatch_without_publication() {
    #[derive(Clone, Copy, Debug)]
    enum BindingMutation {
        ChunkPlan,
        Root,
        DagCodec,
        ArchiveSize,
    }

    let payload = b"every manifest archive binding is independently authoritative";
    let plan = single_file_plan(payload).expect("plan");
    let canonical_manifest = test_manifest(payload, &plan, 0x94);

    for mutation in [
        BindingMutation::ChunkPlan,
        BindingMutation::Root,
        BindingMutation::DagCodec,
        BindingMutation::ArchiveSize,
    ] {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
        let mut manifest = canonical_manifest.clone();
        match mutation {
            BindingMutation::ChunkPlan => manifest.chunk_digest_sha3_256[0] ^= 0x80,
            BindingMutation::Root => {
                *manifest.root_cid.last_mut().expect("non-empty CAR root") ^= 0x80;
            }
            BindingMutation::DagCodec => manifest.dag_codec.0 ^= 0x01,
            BindingMutation::ArchiveSize => manifest.car_size += 1,
        }
        let manifest_id = hex::encode(
            manifest
                .digest()
                .expect("mismatched manifest digest")
                .as_bytes(),
        );
        let mut reader = payload.as_slice();

        let error = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect_err("archive binding mismatch must fail closed");
        let expected_error = match mutation {
            BindingMutation::ChunkPlan => {
                matches!(&error, StorageError::ManifestChunkPlanDigestMismatch)
            }
            BindingMutation::Root => {
                matches!(&error, StorageError::CarArchiveReconstruction { .. })
            }
            BindingMutation::DagCodec => {
                matches!(&error, StorageError::ManifestDagCodecMismatch { .. })
            }
            BindingMutation::ArchiveSize => {
                matches!(&error, StorageError::ManifestCarSizeMismatch { .. })
            }
        };

        assert!(
            expected_error,
            "{mutation:?} produced unexpected error: {error}"
        );
        assert_eq!(backend.manifest_count(), 0);
        assert_eq!(backend.total_bytes(), 0);
        assert!(backend.manifest(&manifest_id).is_none());
        assert!(!backend.manifests_dir.join(manifest_id).exists());
        assert_staging_empty(&backend);
    }
}

#[test]
fn staged_car_reconstruction_rejects_short_trailing_and_corrupt_chunks() {
    let payload = b"bounded staged CAR reconstruction";
    let plan = single_file_plan(payload).expect("plan");
    assert_eq!(plan.chunks.len(), 1, "fixture must use one chunk");
    let manifest = test_manifest(payload, &plan, 0x93);
    let planned = &plan.chunks[0];
    let records = vec![StoredChunkRecord {
        file_name: "chunk_00000.bin".to_owned(),
        offset: planned.offset,
        length: planned.length,
        digest: planned.digest,
        role: None,
    }];

    for (label, staged_bytes) in [
        ("short", payload[..payload.len() - 1].to_vec()),
        ("trailing", [payload.as_slice(), &[0xA5]].concat()),
        ("corrupt", {
            let mut corrupt = payload.to_vec();
            corrupt[0] ^= 0x80;
            corrupt
        }),
    ] {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let chunks_dir = temp_dir.path().join("chunks");
        fs::create_dir(&chunks_dir).expect("create staged chunk directory");
        fs::write(chunks_dir.join("chunk_00000.bin"), staged_bytes).expect("write staged chunk");

        let error = verify_staged_manifest_car_archive(&manifest, &plan, &records, &chunks_dir)
            .expect_err("invalid staged chunk must fail closed");

        assert!(
            matches!(&error, StorageError::CarArchiveReconstruction { .. }),
            "{label} staged chunk produced unexpected error: {error}"
        );
    }
}

#[cfg(unix)]
#[test]
fn staged_car_reconstruction_rejects_symlink_chunks() {
    use std::os::unix::fs::symlink;

    let payload = b"staged CAR reconstruction never follows chunk symlinks";
    let plan = single_file_plan(payload).expect("plan");
    assert_eq!(plan.chunks.len(), 1, "fixture must use one chunk");
    let manifest = test_manifest(payload, &plan, 0x95);
    let planned = &plan.chunks[0];
    let records = vec![StoredChunkRecord {
        file_name: "chunk_00000.bin".to_owned(),
        offset: planned.offset,
        length: planned.length,
        digest: planned.digest,
        role: None,
    }];
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let chunks_dir = temp_dir.path().join("chunks");
    fs::create_dir(&chunks_dir).expect("create staged chunk directory");
    let target = temp_dir.path().join("symlink-target.bin");
    fs::write(&target, payload).expect("write symlink target");
    symlink(&target, chunks_dir.join("chunk_00000.bin")).expect("install staged symlink");

    let error = verify_staged_manifest_car_archive(&manifest, &plan, &records, &chunks_dir)
        .expect_err("staged symlink must fail closed");

    assert!(matches!(
        &error,
        StorageError::CarArchiveReconstruction { .. }
    ));
}

#[test]
fn ingest_manifest_preserves_directory_file_layout() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");

    let files = vec![
        FileEntry {
            path: vec!["assets".to_owned(), "app.js".to_owned()],
            data: b"console.log('sorafs');".to_vec(),
        },
        FileEntry {
            path: vec!["index.html".to_owned()],
            data: b"<!doctype html><title>SoraFS</title>".to_vec(),
        },
    ];
    let (plan, payload) =
        CarBuildPlan::from_files_with_profile(files, sorafs_chunker::ChunkProfile::DEFAULT)
            .expect("directory plan");

    let manifest = manifest_builder_for_plan(&payload, &plan)
        .pin_policy(PinPolicy::default())
        .build()
        .expect("manifest");

    let mut reader = payload.as_slice();
    let manifest_id = backend
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest directory payload");

    let stored = backend.manifest(&manifest_id).expect("stored manifest");
    assert_eq!(stored.files().len(), plan.files.len());
    for (stored_file, planned_file) in stored.files().iter().zip(&plan.files) {
        assert_eq!(stored_file.path, planned_file.path);
        assert_eq!(stored_file.size, planned_file.size);
        assert_eq!(stored_file.first_chunk, planned_file.first_chunk);
        assert_eq!(stored_file.chunk_count, planned_file.chunk_count);
    }

    let rebuilt_plan = stored.to_car_plan(sorafs_chunker::ChunkProfile::DEFAULT);
    assert_eq!(rebuilt_plan.files, plan.files);

    drop(backend);
    let reloaded = StorageBackend::new(temp_config(&temp_dir)).expect("reload backend");
    let stored_reloaded = reloaded.manifest(&manifest_id).expect("reloaded manifest");
    assert_eq!(stored_reloaded.files(), stored.files());
    assert_eq!(
        stored_reloaded.file_by_path(&["assets".to_owned(), "app.js".to_owned()]),
        stored.file_by_path(&["assets".to_owned(), "app.js".to_owned()])
    );
}

#[test]
fn capacity_enforced() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let mut config = temp_config(&temp_dir);
    config = StorageConfig::builder()
        .enabled(true)
        .data_dir(config.data_dir().clone())
        .max_capacity_bytes(iroha_config::base::util::Bytes(16))
        .build();

    let backend = StorageBackend::new(config).expect("backend init");

    let payload = b"this payload is definitely longer than sixteen bytes";
    let plan = single_file_plan(payload).expect("plan");

    let manifest = manifest_builder_for_plan(payload, &plan)
        .pin_policy(PinPolicy::default())
        .build()
        .expect("manifest");

    let mut reader = &payload[..];

    let err = backend
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect_err("should exceed capacity");

    match err {
        StorageError::CapacityExceeded { .. } => {}
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn read_payload_range_returns_expected_bytes() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"The five boxing wizards jump quickly";
    let (_config, backend, _plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, payload);

    let slice = backend
        .read_payload_range(&manifest_id, 4, 5)
        .expect("read range");
    assert_eq!(slice, b"five "[..]);
}

#[test]
fn chunk_slice_returns_expected_metadata() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = vec![0xAA; 64 * 3];
    let (_config, backend, plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, &payload);
    let stored = backend.manifest(&manifest_id).expect("stored manifest");

    let slice = stored.chunk_slice(0, payload.len()).expect("chunk slice");
    assert_eq!(slice.chunk_count(), plan.chunks.len());
    assert_eq!(slice.start_index, 0);
    assert_eq!(slice.end_index, plan.chunks.len().saturating_sub(1));
    for (record, expected) in slice.chunks.iter().zip(&plan.chunks) {
        assert_eq!(record.offset, expected.offset);
        assert_eq!(record.length, expected.length);
        assert_eq!(record.digest, expected.digest);
    }
}

#[test]
fn attach_stripe_layout_persists_roles() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"stripe layout payload";
    let (_config, backend, plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, payload);

    let layout = DaStripeLayout {
        total_stripes: 1,
        shards_per_stripe: plan.chunks.len() as u32,
        row_parity_stripes: 0,
    };
    let chunk_roles: Vec<ChunkRoleMetadata> = plan
        .chunks
        .iter()
        .enumerate()
        .map(|(idx, _)| ChunkRoleMetadata {
            role: ChunkRole::Data,
            group_id: idx as u32,
        })
        .collect();
    backend
        .attach_stripe_layout(&manifest_id, layout, chunk_roles.clone())
        .expect("attach layout");

    let stored = backend.manifest(&manifest_id).expect("stored manifest");
    assert_eq!(stored.stripe_layout(), Some(&layout));
    for (chunk, role) in stored.chunk_files.iter().zip(&chunk_roles) {
        assert_eq!(chunk.role, Some(role.role));
        assert_eq!(chunk.group_id, Some(role.group_id));
    }

    // Reload to ensure metadata persisted on disk.
    drop(backend);
    let reloaded = StorageBackend::new(temp_config(&temp_dir)).expect("reload");
    let stored_reloaded = reloaded.manifest(&manifest_id).expect("stored manifest");
    assert_eq!(stored_reloaded.stripe_layout(), Some(&layout));
    for (chunk, role) in stored_reloaded.chunk_files.iter().zip(chunk_roles) {
        assert_eq!(chunk.role, Some(role.role));
        assert_eq!(chunk.group_id, Some(role.group_id));
    }
}

#[test]
fn attach_stripe_layout_rejects_mismatched_lengths() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"role length check";
    let (_config, backend, plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, payload);

    let layout = DaStripeLayout {
        total_stripes: 1,
        shards_per_stripe: plan.chunks.len() as u32,
        row_parity_stripes: 0,
    };
    let err = backend
        .attach_stripe_layout(&manifest_id, layout, Vec::new())
        .expect_err("mismatched roles should error");
    matches!(
        err,
        StorageError::ChunkRoleLengthMismatch {
            expected: _,
            actual: _
        }
    );
}

#[test]
fn attach_stripe_layout_does_not_mutate_memory_when_persistence_fails() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"stripe metadata failure payload";
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD1);
    let before = backend.manifest(&manifest_id).expect("stored manifest");
    let metadata_path = backend
        .manifests_dir
        .join(&manifest_id)
        .join(METADATA_FILE_NAME);
    fs::remove_file(&metadata_path).expect("remove metadata file");
    fs::create_dir(&metadata_path).expect("block metadata replacement");

    let layout = DaStripeLayout {
        total_stripes: 1,
        shards_per_stripe: before.chunk_count() as u32,
        row_parity_stripes: 0,
    };
    let roles = (0..before.chunk_count())
        .map(|index| ChunkRoleMetadata {
            role: ChunkRole::Data,
            group_id: index as u32,
        })
        .collect();
    assert!(matches!(
        backend.attach_stripe_layout(&manifest_id, layout, roles),
        Err(StorageError::Io(_))
    ));

    let after = backend.manifest(&manifest_id).expect("stored manifest");
    assert_eq!(after.stripe_layout(), before.stripe_layout());
    assert_eq!(after.chunk_files, before.chunk_files);
}

#[test]
fn attach_plan_metadata_validates_plan_and_commits_only_after_persistence() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"logical file metadata payload";
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD2);
    let before = backend.manifest(&manifest_id).expect("stored manifest");

    let mut mismatched_chunks = single_file_plan(payload).expect("plan");
    mismatched_chunks.chunks[0].digest[0] ^= 1;
    assert!(matches!(
        backend.attach_plan_metadata(&manifest_id, &mismatched_chunks, None, None),
        Err(StorageError::ManifestExists { .. })
    ));

    let mut invalid_path = single_file_plan(payload).expect("plan");
    invalid_path.files[0].path = vec!["..".to_owned()];
    assert!(matches!(
        backend.attach_plan_metadata(&manifest_id, &invalid_path, None, None),
        Err(StorageError::InvalidFileLayout { .. })
    ));

    let mut updated_plan = single_file_plan(payload).expect("plan");
    updated_plan.files[0].path = vec!["index.html".to_owned()];
    let metadata_path = backend
        .manifests_dir
        .join(&manifest_id)
        .join(METADATA_FILE_NAME);
    fs::remove_file(&metadata_path).expect("remove metadata file");
    fs::create_dir(&metadata_path).expect("block metadata replacement");
    assert!(matches!(
        backend.attach_plan_metadata(&manifest_id, &updated_plan, None, None),
        Err(StorageError::Io(_))
    ));

    let after = backend.manifest(&manifest_id).expect("stored manifest");
    assert_eq!(after.files(), before.files());
    assert_eq!(after.chunk_files, before.chunk_files);
}

#[test]
fn chunk_slice_rejects_misaligned_range() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = vec![0xBB; 128];
    let (_config, backend, _plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, &payload);
    let stored = backend.manifest(&manifest_id).expect("stored manifest");

    let err = stored
        .chunk_slice(1, 4)
        .expect_err("misaligned slice must fail");
    assert!(matches!(err, StorageError::RangeOutOfBounds { .. }));
}

#[test]
fn load_manifest_round_trips_original_manifest() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"manifest payload round trip bytes";
    let (_config, backend, _plan, manifest, manifest_id) =
        ingest_default_payload(&temp_dir, payload);
    let stored = backend.manifest(&manifest_id).expect("stored manifest");

    let decoded = stored.load_manifest().expect("load manifest");
    assert_eq!(decoded, manifest);
}

#[test]
fn retention_epoch_persists_in_metadata() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");

    let payload = b"retention epoch persistence";
    let plan = single_file_plan(payload).expect("plan");
    let mut policy = PinPolicy::default();
    policy.retention_epoch = 200;

    let manifest = manifest_builder_for_plan(payload, &plan)
        .pin_policy(policy)
        .add_metadata(
            sorafs_manifest::retention::RETENTION_DEAL_END_EPOCH_KEY,
            "150",
        )
        .add_metadata(
            sorafs_manifest::retention::RETENTION_GOVERNANCE_CAP_EPOCH_KEY,
            "180",
        )
        .build()
        .expect("manifest");

    let mut reader = &payload[..];
    let manifest_id = backend
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest");

    let stored = backend.manifest(&manifest_id).expect("stored");
    assert_eq!(stored.retention_epoch(), 150);
    let source = stored.retention_source().expect("retention source");
    assert_eq!(
        source.sources,
        vec![sorafs_manifest::retention::RetentionSourceKindV1::DealEnd]
    );

    drop(backend);
    let reloaded = StorageBackend::new(temp_config(&temp_dir)).expect("reload");
    let stored_reloaded = reloaded.manifest(&manifest_id).expect("stored manifest");
    assert_eq!(stored_reloaded.retention_epoch(), 150);
    let source_reloaded = stored_reloaded
        .retention_source()
        .expect("retention source");
    assert_eq!(
        source_reloaded.sources,
        vec![sorafs_manifest::retention::RetentionSourceKindV1::DealEnd]
    );
}

#[test]
fn restart_rejects_noncanonical_or_unbound_retention_sources() {
    for case in 0..4_u8 {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let (config, backend, manifest_id) =
            ingest_test_payload(&temp_dir, b"retention source tamper", 0xB0 + case);

        match case {
            0 => {
                rewrite_manifest_record(&backend, &manifest_id, |record| {
                    record
                        .retention_source
                        .as_mut()
                        .expect("retention source")
                        .effective_epoch = 1;
                });
            }
            1 => {
                rewrite_manifest_record(&backend, &manifest_id, |record| {
                    record.retention_source = None;
                });
            }
            2 => {
                rewrite_manifest_index(&backend, |index| {
                    index.entries[0]
                        .retention_source
                        .as_mut()
                        .expect("retention source")
                        .version ^= 1;
                });
            }
            3 => {
                let rewrite_source = |source: &mut RetentionSourceV1| {
                    source.pin_policy_epoch = 7;
                    source.effective_epoch = 7;
                    source.sources =
                        vec![sorafs_manifest::retention::RetentionSourceKindV1::PinPolicy];
                };
                rewrite_manifest_record(&backend, &manifest_id, |record| {
                    record.retention_epoch = 7;
                    rewrite_source(record.retention_source.as_mut().expect("retention source"));
                });
                rewrite_manifest_index(&backend, |index| {
                    index.entries[0].retention_epoch = 7;
                    rewrite_source(
                        index.entries[0]
                            .retention_source
                            .as_mut()
                            .expect("retention source"),
                    );
                });
            }
            _ => unreachable!("bounded test case"),
        }

        drop(backend);
        assert_corrupt_storage_state(config);
    }
}

#[test]
fn last_access_persists_after_reads() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"last access persistence";
    let (_config, backend, _plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, payload);

    let stored = backend.manifest(&manifest_id).expect("stored");
    let initial_access = stored.last_access();
    assert!(initial_access > 0);

    let _slice = backend
        .read_payload_range(&manifest_id, 0, 4)
        .expect("read");

    let updated = backend.manifest(&manifest_id).expect("stored");
    assert!(updated.last_access() > initial_access);

    drop(backend);
    let reloaded = StorageBackend::new(temp_config(&temp_dir)).expect("reload");
    let stored_reloaded = reloaded.manifest(&manifest_id).expect("stored");
    assert_eq!(stored_reloaded.last_access(), updated.last_access());
}

#[test]
fn evict_manifest_removes_files_and_updates_index() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"payload for eviction";
    let (_config, backend, plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, payload);

    let stored = backend.manifest(&manifest_id).expect("stored");
    let manifest_dir = stored.manifest_path().parent().expect("manifest dir");
    assert!(manifest_dir.exists());

    let freed = backend
        .evict_manifest(&manifest_id)
        .expect("evict manifest");
    assert_eq!(freed, plan.content_length);
    assert!(backend.manifest(&manifest_id).is_none());
    assert_eq!(backend.manifest_count(), 0);
    assert_eq!(backend.total_bytes(), 0);
    assert!(!manifest_dir.exists());

    drop(backend);
    let reloaded = StorageBackend::new(temp_config(&temp_dir)).expect("reload");
    assert_eq!(reloaded.manifest_count(), 0);
}

#[test]
fn eviction_waits_for_active_manifest_io_lease() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"active readers must not race eviction";
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD1);
    let backend = Arc::new(backend);
    let stored = backend.manifest(&manifest_id).expect("stored manifest");
    let read_lease = stored
        .io_lock
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (done_tx, done_rx) = mpsc::channel();
    let worker_backend = Arc::clone(&backend);
    let worker_manifest_id = manifest_id.clone();
    let worker = thread::spawn(move || {
        let result = worker_backend.evict_manifest(&worker_manifest_id);
        done_tx.send(result).expect("send eviction result");
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    while backend.state.try_read().is_ok() {
        assert!(
            Instant::now() < deadline,
            "eviction worker did not reach the manifest I/O lease"
        );
        thread::yield_now();
    }
    assert!(
        matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "eviction must remain blocked while a reader holds the manifest lease"
    );

    drop(read_lease);
    assert_eq!(
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("eviction must finish after releasing the reader")
            .expect("eviction succeeds"),
        payload.len() as u64
    );
    worker.join().expect("eviction worker joins");
    assert!(backend.manifest(&manifest_id).is_none());
}

#[test]
fn access_metadata_update_cannot_resurrect_evicted_manifest() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"access metadata must share the manifest lifecycle lease";
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD2);
    let manifest_dir = backend.manifests_dir.join(&manifest_id);
    let backend = Arc::new(backend);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let access_backend = Arc::clone(&backend);
    let access_manifest_id = manifest_id.clone();
    let access = thread::spawn(move || {
        access_backend.with_manifest_for_access(&access_manifest_id, |_| {
            entered_tx.send(()).expect("announce active access");
            release_rx.recv().expect("release active access");
            Ok(())
        })
    });
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("access operation enters protected section");

    let (evicted_tx, evicted_rx) = mpsc::channel();
    let evict_backend = Arc::clone(&backend);
    let evict_manifest_id = manifest_id.clone();
    let eviction = thread::spawn(move || {
        evicted_tx
            .send(evict_backend.evict_manifest(&evict_manifest_id))
            .expect("send eviction result");
    });
    assert!(
        matches!(
            evicted_rx.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "eviction must wait for access metadata and payload work"
    );

    release_tx.send(()).expect("release access operation");
    access
        .join()
        .expect("access worker joins")
        .expect("access succeeds");
    evicted_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("eviction completes")
        .expect("eviction succeeds");
    eviction.join().expect("eviction worker joins");

    assert!(!manifest_dir.exists());
    assert!(backend.manifest(&manifest_id).is_none());
}

#[test]
fn to_car_plan_matches_stored_chunks() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = vec![0xCC; 96];
    let (_config, backend, plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, &payload);
    let stored = backend.manifest(&manifest_id).expect("stored manifest");

    let rebuilt = stored.to_car_plan(sorafs_chunker::ChunkProfile::DEFAULT);
    assert_eq!(rebuilt.chunk_profile, plan.chunk_profile);
    assert_eq!(rebuilt.content_length, plan.content_length);
    assert_eq!(rebuilt.chunks, plan.chunks);
    assert_eq!(rebuilt.payload_digest, plan.payload_digest);
    assert_eq!(rebuilt.files, plan.files);

    let hint = TaikaiSegmentHint {
        event: "event-a".to_owned(),
        stream: "stream-a".to_owned(),
        rendition: "1080p".to_owned(),
        sequence: 7,
        payload_len: Some(plan.content_length),
        payload_digest: Some(*plan.payload_digest.as_bytes()),
    };
    let fallible = stored
        .try_to_car_plan_with_hint(sorafs_chunker::ChunkProfile::DEFAULT, Some(&hint))
        .expect("fallibly rebuild CAR plan with Taikai hint");
    assert_eq!(fallible.files, plan.files);
    assert_eq!(fallible.chunks.len(), plan.chunks.len());
    assert!(
        fallible
            .chunks
            .iter()
            .all(|chunk| chunk.taikai_segment_hint.as_ref() == Some(&hint))
    );
}

#[test]
fn sample_por_returns_proofs() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = (0..(sorafs_car::POR_LEAF_SIZE * 4 + 17))
        .map(|index| u8::try_from(index % 251).expect("fixture byte"))
        .collect::<Vec<_>>();
    let (_config, backend, _plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, &payload);

    let stored = backend.manifest(&manifest_id).expect("stored manifest");
    let leaf_count = stored.por_tree().leaf_count_u64();
    let collision_seed = (0u64..)
        .find(|seed| {
            let first = sorafs_car::splitmix64(*seed);
            let second = sorafs_car::splitmix64(first);
            first % leaf_count == second % leaf_count
        })
        .expect("bounded fixture has a SplitMix reduction collision");
    let expected_indices = PorSampleIndices::new(leaf_count, 4, collision_seed)
        .expect("build shared canonical sample schedule")
        .map(|index| usize::try_from(index).expect("fixture index fits usize"))
        .collect::<Vec<_>>();
    let samples = backend
        .sample_por(&manifest_id, 4, collision_seed)
        .expect("PoR samples");
    let expected = stored.por_tree().leaf_count().min(4);
    assert_eq!(samples.len(), expected);
    assert_eq!(
        samples.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
        expected_indices,
        "provider storage sampling must use the shared collision schedule"
    );
    let root = *stored.por_tree().root();

    for (_idx, proof) in samples {
        assert!(proof.verify(&root));
    }
}

#[test]
fn sample_por_rejects_unbounded_sample_count() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
    let requested = usize::try_from(MAX_PROOF_STREAM_SAMPLE_COUNT)
        .expect("u32 PoR sample ceiling must fit usize")
        + 1;

    assert!(matches!(
        backend.sample_por("missing-manifest", requested, 7),
        Err(StorageError::PorSampleCountTooLarge {
            requested: found,
            maximum: MAX_PROOF_STREAM_SAMPLE_COUNT,
        }) if found == requested
    ));
}

#[test]
fn chunk_by_digest_returns_record() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"deterministic chunk access";
    let (_config, backend, plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, payload);

    let first_chunk = plan.chunks.first().expect("at least one chunk");
    let record = backend
        .chunk_by_digest(&manifest_id, &first_chunk.digest)
        .expect("chunk metadata");
    assert_eq!(record.offset, first_chunk.offset);
    assert_eq!(record.length, first_chunk.length);
    assert_eq!(record.digest, first_chunk.digest);
    assert!(record.path.exists(), "chunk file must exist on disk");
}

#[test]
fn chunk_by_digest_missing_returns_error() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"missing chunk digests";
    let (_config, backend, _plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, payload);

    let missing = [0xFFu8; 32];
    let err = backend
        .chunk_by_digest(&manifest_id, &missing)
        .expect_err("chunk should be missing");
    match err {
        StorageError::ChunkNotFound {
            manifest_id: mid, ..
        } => {
            assert_eq!(mid, manifest_id);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn read_chunk_returns_bytes() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"stream chunk payload";
    let (_config, backend, plan, _manifest, manifest_id) =
        ingest_default_payload(&temp_dir, payload);

    let chunk = plan.chunks.first().expect("chunk");
    let bytes = backend
        .read_chunk(&manifest_id, &chunk.digest)
        .expect("chunk bytes");
    assert_eq!(bytes, payload);
}

#[test]
fn same_length_chunk_corruption_fails_all_read_paths() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"immutable chunks must be verified before every read";
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xB1);
    let chunk = backend
        .manifest(&manifest_id)
        .and_then(|stored| stored.chunk(0).cloned())
        .expect("stored chunk");

    let mut corrupted = payload.to_vec();
    corrupted[0] ^= 0x80;
    fs::write(&chunk.path, &corrupted).expect("replace chunk with same-length corruption");

    assert!(matches!(
        backend.read_chunk(&manifest_id, &chunk.digest),
        Err(StorageError::ChunkStore(ChunkStoreError::DigestMismatch {
            chunk_index: 0
        }))
    ));
    assert!(matches!(
        backend.read_payload_range(&manifest_id, 0, payload.len()),
        Err(StorageError::ChunkStore(ChunkStoreError::DigestMismatch {
            chunk_index: 0
        }))
    ));
    assert!(matches!(
        backend.sample_por(&manifest_id, 1, 42),
        Err(StorageError::ChunkStore(ChunkStoreError::DigestMismatch {
            chunk_index: 0
        }))
    ));
}

#[cfg(unix)]
#[test]
fn chunk_reads_reject_symlink_replacement() {
    use std::os::unix::fs::symlink;

    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"symlink replacement must fail closed";
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xB2);
    let chunk = backend
        .manifest(&manifest_id)
        .and_then(|stored| stored.chunk(0).cloned())
        .expect("stored chunk");
    let replacement = canonical_temp_path(&temp_dir).join("replacement.bin");
    fs::write(&replacement, payload).expect("write replacement");
    fs::remove_file(&chunk.path).expect("remove stored chunk");
    symlink(&replacement, &chunk.path).expect("install symlink");

    assert_chunk_read_paths_reject_io(&backend, &manifest_id, &chunk.digest, payload.len());
}

#[cfg(unix)]
#[test]
fn chunk_reads_reject_hard_link_aliases() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"hard-linked chunks must fail closed";
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xB3);
    let chunk = backend
        .manifest(&manifest_id)
        .and_then(|stored| stored.chunk(0).cloned())
        .expect("stored chunk");
    let alias = canonical_temp_path(&temp_dir).join("chunk-alias.bin");
    fs::hard_link(&chunk.path, &alias).expect("create chunk hard link");

    assert_chunk_read_paths_reject_io(&backend, &manifest_id, &chunk.digest, payload.len());
}

#[test]
fn pdp_commitment_tree_and_witnesses_survive_restart() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = (0..300_000_u32)
        .map(|index| (index.wrapping_mul(31) & 0xff) as u8)
        .collect::<Vec<_>>();
    let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xE1);
    let stored = backend.manifest(&manifest_id).expect("stored manifest");
    let commitment = stored
        .pdp_commitment()
        .cloned()
        .expect("non-empty payload commitment");
    let commitment_digest = commitment.commitment_digest().expect("commitment digest");
    assert_eq!(stored.pdp_commitment_digest(), Some(&commitment_digest));
    let tree = stored.pdp_tree().expect("runtime PDP tree");
    assert_eq!(tree.hot_root(), commitment.commitment_root_hot);
    assert_eq!(tree.segment_root(), commitment.commitment_root_segment);
    assert_eq!(tree.payload_len(), payload.len() as u64);
    assert_eq!(
        stored.pdp_tree_memory_bytes(),
        pdp_tree_memory_for_payload(payload.len() as u64).expect("tree memory")
    );
    let samples = vec![
        PdpSampleV1 {
            segment_index: 0,
            hot_leaf_indices: vec![0, 7, 63],
        },
        PdpSampleV1 {
            segment_index: 1,
            hot_leaf_indices: vec![0, 9],
        },
    ];
    let before = backend
        .prove_pdp_samples(&manifest_id, &samples)
        .expect("PDP witnesses before restart");
    assert_eq!(before.len(), 2);
    assert_eq!(before[0].hot_leaves[0].leaf_bytes, payload[..4_096]);
    let retained = backend.pdp_tree_memory_bytes();
    drop(stored);
    drop(backend);

    let reloaded = StorageBackend::new(config).expect("restart backend");
    assert_eq!(reloaded.pdp_tree_memory_bytes(), retained);
    let restored = reloaded.manifest(&manifest_id).expect("restored manifest");
    assert_eq!(restored.pdp_commitment(), Some(&commitment));
    assert_eq!(restored.pdp_commitment_digest(), Some(&commitment_digest));
    assert_eq!(
        reloaded
            .prove_pdp_samples(&manifest_id, &samples)
            .expect("PDP witnesses after restart"),
        before
    );
}

#[test]
fn persisted_por_commitment_is_bounded_by_chunk_count_not_leaf_count() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = (0..2_097_152_u32)
        .map(|index| (index.wrapping_mul(17) & 0xff) as u8)
        .collect::<Vec<_>>();
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xE0);
    let stored = backend.manifest(&manifest_id).expect("stored manifest");
    let metadata_path = stored
        .manifest_path()
        .parent()
        .expect("manifest directory")
        .join(METADATA_FILE_NAME);
    let metadata_bytes = fs::read(&metadata_path).expect("read bounded metadata");
    let record: StoredManifestRecord =
        norito::decode_from_bytes(&metadata_bytes).expect("decode metadata");
    let tree = stored.por_tree_ref();
    assert!(tree.segment_count() > tree.chunks().len());
    assert!(tree.leaf_count() > tree.segment_count());
    assert_eq!(
        record.por_commitment.chunks.len(),
        stored.chunk_count(),
        "persistent PoR summary has exactly one bounded entry per content chunk"
    );
    assert_eq!(record.por_commitment.leaf_count, tree.leaf_count() as u64);
    let linear_chunk_bound = 16_384_usize
        .checked_add(stored.chunk_count().saturating_mul(512))
        .expect("metadata size bound");
    assert!(
        metadata_bytes.len() <= linear_chunk_bound,
        "{} bytes of metadata exceeded O(chunk count) bound {linear_chunk_bound} for {} PoR leaves",
        metadata_bytes.len(),
        tree.leaf_count()
    );
}

#[test]
fn restart_rejects_tampered_pdp_por_and_payload_bindings() {
    for case in 0_u8..10 {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = vec![case.wrapping_add(1); 300_000];
        let (config, backend, manifest_id) =
            ingest_test_payload(&temp_dir, &payload, 0xE2_u8.wrapping_add(case));
        match case {
            0 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                record
                    .pdp_commitment
                    .as_mut()
                    .expect("commitment")
                    .commitment_root_hot[0] ^= 0x80;
            }),
            1 => rewrite_manifest_index(&backend, |index| {
                index.entries[0]
                    .pdp_commitment_digest
                    .as_mut()
                    .expect("commitment digest")[0] ^= 0x40;
            }),
            2 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                record
                    .pdp_commitment
                    .as_mut()
                    .expect("commitment")
                    .manifest_digest[0] ^= 0x20;
            }),
            3 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                record
                    .pdp_commitment
                    .as_mut()
                    .expect("commitment")
                    .sealed_at += 1;
            }),
            4 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                record
                    .pdp_commitment
                    .as_mut()
                    .expect("commitment")
                    .sample_window += 1;
            }),
            5 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                record
                    .pdp_commitment
                    .as_mut()
                    .expect("commitment")
                    .hot_leaf_count += 1;
            }),
            6 => rewrite_manifest_record(&backend, &manifest_id, |record| {
                record.por_commitment.root[0] ^= 0x10;
            }),
            7 => {
                rewrite_manifest_record(&backend, &manifest_id, |record| {
                    record.payload_digest[0] ^= 0x08;
                });
                rewrite_manifest_index(&backend, |index| {
                    index.entries[0].payload_digest[0] ^= 0x08;
                });
            }
            8 => {
                let metadata_path = backend
                    .manifests_dir
                    .join(&manifest_id)
                    .join(METADATA_FILE_NAME);
                let bytes = fs::read(&metadata_path).expect("read manifest metadata");
                let mut record: StoredManifestRecord =
                    norito::decode_from_bytes(&bytes).expect("decode manifest metadata");
                let commitment = record.pdp_commitment.as_mut().expect("commitment");
                commitment.commitment_root_segment[0] ^= 0x04;
                let digest = commitment.commitment_digest().expect("commitment digest");
                fs::write(
                    &metadata_path,
                    norito::to_bytes(&record).expect("encode manifest metadata"),
                )
                .expect("rewrite manifest metadata");
                rewrite_manifest_index(&backend, |index| {
                    index.entries[0].pdp_commitment_digest = Some(digest);
                });
            }
            9 => {
                let metadata_path = backend
                    .manifests_dir
                    .join(&manifest_id)
                    .join(METADATA_FILE_NAME);
                let bytes = fs::read(&metadata_path).expect("read manifest metadata");
                let mut record: StoredManifestRecord =
                    norito::decode_from_bytes(&bytes).expect("decode manifest metadata");
                record.por_commitment.root[0] ^= 0x02;
                let digest = record
                    .por_commitment
                    .digest()
                    .expect("PoR commitment digest");
                fs::write(
                    &metadata_path,
                    norito::to_bytes(&record).expect("encode manifest metadata"),
                )
                .expect("rewrite manifest metadata");
                rewrite_manifest_index(&backend, |index| {
                    index.entries[0].por_commitment_digest = digest;
                });
            }
            _ => unreachable!(),
        }
        drop(backend);
        assert!(
            matches!(
                StorageBackend::new(config),
                Err(StorageError::CorruptStorageState { .. })
            ),
            "tampering case {case} must fail closed"
        );
    }
}

#[test]
fn restart_rejects_persisted_por_root_not_bound_to_manifest() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"persisted PoR roots remain bound across provider restart";
    let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xE9);
    let mut tampered_commitment_digest = None;
    rewrite_manifest_record(&backend, &manifest_id, |record| {
        record.por_commitment.root[0] ^= 0x40;
        tampered_commitment_digest = Some(
            record
                .por_commitment
                .digest()
                .expect("tampered PoR commitment digest"),
        );
    });
    rewrite_manifest_index(&backend, |index| {
        index.entries[0].por_commitment_digest =
            tampered_commitment_digest.expect("tampered commitment digest recorded");
    });
    drop(backend);

    let error = StorageBackend::new(config)
        .expect_err("restart must reject a persisted PoR root detached from its manifest");
    match error {
        StorageError::CorruptStorageState { reason, .. } => assert_eq!(
            reason,
            "persisted PoR root does not match the canonical manifest commitment"
        ),
        other => panic!("unexpected restart error: {other:?}"),
    }
}

#[test]
fn empty_payload_has_no_pdp_commitment_or_tree() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let config = temp_config(&temp_dir);
    let backend = StorageBackend::new(config.clone()).expect("backend init");
    let payload = [];
    let plan = empty_file_plan();
    let manifest = test_manifest(&payload, &plan, 0xEA);
    let mut reader = payload.as_slice();
    let manifest_id = backend
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest empty payload");
    let stored = backend
        .manifest(&manifest_id)
        .expect("stored empty manifest");
    assert_eq!(stored.content_length(), 0);
    assert_eq!(stored.chunk_count(), 0);
    assert!(stored.pdp_commitment().is_none());
    assert!(stored.pdp_commitment_digest().is_none());
    assert!(stored.pdp_tree().is_none());
    assert_eq!(stored.pdp_tree_memory_bytes(), 0);
    assert!(stored.por_commitment_digest().is_some());
    assert!(stored.por_tree_ref().is_empty());
    assert_eq!(backend.pdp_tree_memory_bytes(), 0);
    assert!(matches!(
        backend.prove_pdp_samples(&manifest_id, &first_pdp_sample()),
        Err(StorageError::PdpUnavailable { .. })
    ));
    drop(stored);
    drop(backend);

    let restarted = StorageBackend::new(config).expect("restart empty payload");
    let restored = restarted
        .manifest(&manifest_id)
        .expect("restored empty payload");
    assert!(restored.pdp_commitment().is_none());
    assert!(restored.pdp_tree().is_none());
    assert!(restored.por_tree_ref().is_empty());
    assert_eq!(restarted.pdp_tree_memory_bytes(), 0);
}

#[test]
fn empty_payload_rejects_noncanonical_por_summary_geometry_and_root() {
    for case in 0_u8..4 {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let config = temp_config(&temp_dir);
        let backend = StorageBackend::new(config.clone()).expect("backend init");
        let payload = [];
        let plan = empty_file_plan();
        let manifest = test_manifest(&payload, &plan, 0xD0_u8.wrapping_add(case));
        let mut reader = payload.as_slice();
        let manifest_id = backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest empty payload");
        let metadata_path = backend
            .manifests_dir
            .join(&manifest_id)
            .join(METADATA_FILE_NAME);
        let bytes = fs::read(&metadata_path).expect("read manifest metadata");
        let mut record: StoredManifestRecord =
            norito::decode_from_bytes(&bytes).expect("decode manifest metadata");
        match case {
            0 => record.por_commitment.chunk_count = 1,
            1 => record.por_commitment.segment_count = 1,
            2 => record.por_commitment.leaf_count = 1,
            3 => record.por_commitment.root[0] ^= 0x01,
            _ => unreachable!(),
        }
        let digest = record
            .por_commitment
            .digest()
            .expect("PoR commitment digest");
        fs::write(
            &metadata_path,
            norito::to_bytes(&record).expect("encode manifest metadata"),
        )
        .expect("rewrite manifest metadata");
        rewrite_manifest_index(&backend, |index| {
            index.entries[0].por_commitment_digest = digest;
        });
        drop(backend);
        assert!(
            matches!(
                StorageBackend::new(config),
                Err(StorageError::CorruptStorageState { .. })
            ),
            "empty PoR tampering case {case} must fail closed"
        );
    }
}

#[test]
fn pdp_tree_budget_rejects_ingest_and_restart_overcommit() {
    let payload = vec![0xA5; 300_000];
    let required = pdp_tree_memory_for_payload(payload.len() as u64).expect("PDP tree estimate");
    assert!(required > 0);

    let ingest_dir = tempfile::tempdir().expect("create ingest temp dir");
    let ingest_config = temp_config_with_pdp_limit(&ingest_dir, required - 1);
    let ingest_backend = StorageBackend::new(ingest_config).expect("backend init");
    let plan = single_file_plan(&payload).expect("plan");
    let manifest = test_manifest(&payload, &plan, 0xEB);
    let mut reader = payload.as_slice();
    assert!(matches!(
        ingest_backend.ingest_manifest(&manifest, &plan, &mut reader),
        Err(StorageError::PdpTreeMemoryExceeded {
            required: found,
            available
        }) if found == required && available == required - 1
    ));
    assert_eq!(ingest_backend.manifest_count(), 0);
    assert_eq!(ingest_backend.pdp_tree_memory_bytes(), 0);
    assert_eq!(ingest_backend.reserved_pdp_tree_memory_bytes(), 0);

    let restart_dir = tempfile::tempdir().expect("create restart temp dir");
    let generous = temp_config_with_pdp_limit(&restart_dir, required);
    let backend = StorageBackend::new(generous).expect("backend init");
    let manifest = test_manifest(&payload, &plan, 0xEC);
    let mut reader = payload.as_slice();
    backend
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest within tree budget");
    drop(backend);
    let constrained = temp_config_with_pdp_limit(&restart_dir, required - 1);
    assert!(matches!(
        StorageBackend::new(constrained),
        Err(StorageError::PdpTreeMemoryExceeded {
            required: found,
            available
        }) if found == required && available == required - 1
    ));
}

#[test]
fn backend_rejects_invalid_direct_pdp_configuration_before_filesystem_mutation() {
    for (sample_window, memory_limit) in [(0, 1), (501, 1), (1, 0)] {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let data_dir = canonical_temp_path(&temp_dir).join("storage");
        let config = StorageConfig::builder()
            .enabled(true)
            .data_dir(data_dir.clone())
            .pdp_sample_window(sample_window)
            .pdp_tree_memory_limit_bytes(iroha_config::base::util::Bytes(memory_limit))
            .build();
        assert!(StorageBackend::new(config).is_err());
        assert!(
            !data_dir.exists(),
            "invalid PDP config must fail before creating storage"
        );
    }
}

#[test]
fn uncertain_chunk_directory_publication_fail_stops_backend() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let backend = StorageBackend::new(temp_config(&temp_dir)).expect("backend init");
    let chunks_dir = backend.root_dir().join("uncertain-chunks");
    assert!(matches!(
        backend.ensure_chunk_publication_durable(
            DirectoryPublicationStatus::PublishedButDurabilityUncertain,
            &chunks_dir,
        ),
        Err(StorageError::DurabilityUncertain { .. })
    ));
    assert!(matches!(
        backend.ensure_durability_healthy(),
        Err(StorageError::DurabilityPoisoned { .. })
    ));
    assert!(matches!(
        backend.read_payload_range("missing", 0, 1),
        Err(StorageError::DurabilityPoisoned { .. })
    ));
}

#[test]
fn restart_sums_all_retained_pdp_trees_against_budget() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let first_payload = vec![0x91; 300_000];
    let second_payload = vec![0x92; 300_000];
    let per_tree =
        pdp_tree_memory_for_payload(first_payload.len() as u64).expect("PDP tree estimate");
    let total_limit = per_tree.checked_mul(2).expect("two-tree budget");
    let generous = temp_config_with_pdp_limit(&temp_dir, total_limit);
    let backend = StorageBackend::new(generous).expect("backend init");
    for (payload, root) in [(&first_payload, 0xE7), (&second_payload, 0xE8)] {
        let plan = single_file_plan(payload).expect("plan");
        let manifest = test_manifest(payload, &plan, root);
        let mut reader = payload.as_slice();
        backend
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest within summed budget");
    }
    assert_eq!(backend.pdp_tree_memory_bytes(), total_limit);
    drop(backend);

    let constrained = temp_config_with_pdp_limit(&temp_dir, total_limit - 1);
    assert!(matches!(
        StorageBackend::new(constrained),
        Err(StorageError::PdpTreeMemoryExceeded {
            required,
            available
        }) if required == per_tree && available == per_tree - 1
    ));
}

#[test]
fn pdp_tree_reservation_blocks_concurrent_ingest_and_releases_on_failure() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = vec![0xB6; 300_000];
    let required = pdp_tree_memory_for_payload(payload.len() as u64).expect("PDP tree estimate");
    let config = temp_config_with_pdp_limit(&temp_dir, required);
    let backend = Arc::new(StorageBackend::new(config).expect("backend init"));
    let plan = single_file_plan(&payload).expect("plan");
    let first_manifest = test_manifest(&payload, &plan, 0xED);
    let second_manifest = test_manifest(&payload, &plan, 0xEE);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let mut gated = GatedReader {
        bytes: Cursor::new(payload.clone()),
        entered: Some(entered_tx),
        release: release_rx,
        fail_after_release: true,
    };
    let worker_backend = Arc::clone(&backend);
    let worker_plan = plan.clone();
    let worker = thread::spawn(move || {
        worker_backend.ingest_manifest(&first_manifest, &worker_plan, &mut gated)
    });
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("first ingest reaches payload read");
    assert_eq!(backend.reserved_pdp_tree_memory_bytes(), required);

    let mut competing_reader = payload.as_slice();
    assert!(matches!(
        backend.ingest_manifest(&second_manifest, &plan, &mut competing_reader),
        Err(StorageError::PdpTreeMemoryExceeded {
            required: found,
            available: 0
        }) if found == required
    ));
    release_tx.send(()).expect("release failed ingest");
    assert!(worker.join().expect("worker joins").is_err());
    assert_eq!(backend.reserved_pdp_tree_memory_bytes(), 0);
    assert_eq!(backend.pdp_tree_memory_bytes(), 0);

    let mut retry_reader = payload.as_slice();
    backend
        .ingest_manifest(&second_manifest, &plan, &mut retry_reader)
        .expect("reservation released for retry");
    assert_eq!(backend.pdp_tree_memory_bytes(), required);
    assert_eq!(backend.reserved_pdp_tree_memory_bytes(), 0);
}

#[test]
fn pdp_tree_budget_is_released_after_eviction() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let first_payload = vec![0xC7; 300_000];
    let second_payload = vec![0xD8; 300_000];
    let required =
        pdp_tree_memory_for_payload(first_payload.len() as u64).expect("PDP tree estimate");
    let config = temp_config_with_pdp_limit(&temp_dir, required);
    let backend = StorageBackend::new(config).expect("backend init");
    let first_plan = single_file_plan(&first_payload).expect("first plan");
    let first_manifest = test_manifest(&first_payload, &first_plan, 0xEF);
    let mut first_reader = first_payload.as_slice();
    let first_id = backend
        .ingest_manifest(&first_manifest, &first_plan, &mut first_reader)
        .expect("first ingest");
    assert_eq!(backend.pdp_tree_memory_bytes(), required);

    let second_plan = single_file_plan(&second_payload).expect("second plan");
    let second_manifest = test_manifest(&second_payload, &second_plan, 0xF0);
    let mut blocked_reader = second_payload.as_slice();
    assert!(matches!(
        backend.ingest_manifest(&second_manifest, &second_plan, &mut blocked_reader),
        Err(StorageError::PdpTreeMemoryExceeded { available: 0, .. })
    ));
    backend
        .evict_manifest(&first_id)
        .expect("evict first manifest");
    assert_eq!(backend.pdp_tree_memory_bytes(), 0);

    let mut admitted_reader = second_payload.as_slice();
    backend
        .ingest_manifest(&second_manifest, &second_plan, &mut admitted_reader)
        .expect("second ingest after eviction");
    assert_eq!(backend.pdp_tree_memory_bytes(), required);
}

#[test]
fn pdp_witnesses_reject_noncanonical_duplicate_and_out_of_range_samples() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = vec![0x19; 300_000];
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xF1);
    let invalid_samples = vec![
        Vec::new(),
        vec![PdpSampleV1 {
            segment_index: 0,
            hot_leaf_indices: Vec::new(),
        }],
        vec![
            PdpSampleV1 {
                segment_index: 0,
                hot_leaf_indices: vec![0],
            },
            PdpSampleV1 {
                segment_index: 0,
                hot_leaf_indices: vec![1],
            },
        ],
        vec![
            PdpSampleV1 {
                segment_index: 1,
                hot_leaf_indices: vec![0],
            },
            PdpSampleV1 {
                segment_index: 0,
                hot_leaf_indices: vec![0],
            },
        ],
        vec![PdpSampleV1 {
            segment_index: 2,
            hot_leaf_indices: vec![0],
        }],
        vec![PdpSampleV1 {
            segment_index: 0,
            hot_leaf_indices: vec![0, 0],
        }],
        vec![PdpSampleV1 {
            segment_index: 0,
            hot_leaf_indices: vec![2, 1],
        }],
        vec![PdpSampleV1 {
            segment_index: 0,
            hot_leaf_indices: vec![64],
        }],
        vec![PdpSampleV1 {
            segment_index: 1,
            hot_leaf_indices: vec![10],
        }],
    ];
    for (case, samples) in invalid_samples.iter().enumerate() {
        assert!(
            matches!(
                backend.prove_pdp_samples(&manifest_id, samples),
                Err(StorageError::PdpWitness { .. })
            ),
            "invalid sample case {case} must fail before returning a witness"
        );
    }
}

#[cfg(unix)]
#[test]
fn pdp_witness_reads_reject_symlink_and_hardlink_chunks() {
    use std::os::unix::fs::symlink;

    for hardlink in [false, true] {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = vec![0x2A; 32_768];
        let (_config, backend, manifest_id) =
            ingest_test_payload(&temp_dir, &payload, if hardlink { 0xF2 } else { 0xF3 });
        let chunk = backend
            .manifest(&manifest_id)
            .and_then(|stored| stored.chunk(0).cloned())
            .expect("stored chunk");
        let alias = canonical_temp_path(&temp_dir).join("pdp-chunk-alias.bin");
        if hardlink {
            fs::hard_link(&chunk.path, &alias).expect("create hard link");
        } else {
            fs::write(&alias, &payload).expect("write symlink target");
            fs::remove_file(&chunk.path).expect("remove stored chunk");
            symlink(&alias, &chunk.path).expect("install symlink");
        }
        assert!(matches!(
            backend.prove_pdp_samples(&manifest_id, &first_pdp_sample()),
            Err(StorageError::PdpWitness { .. })
        ));
    }
}

#[test]
fn pdp_witness_rejects_chunk_mutation_during_exact_read() {
    let _serial = CHUNK_READ_TEST_SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = vec![0x3B; 32_768];
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xF4);
    let backend = Arc::new(backend);
    let chunk = backend
        .manifest(&manifest_id)
        .and_then(|stored| stored.chunk(0).cloned())
        .expect("stored chunk");
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    *CHUNK_READ_TEST_HOOK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ChunkReadTestHook {
        path: chunk.path.clone(),
        entered: entered_tx,
        release: release_rx,
    });
    let proof_backend = Arc::clone(&backend);
    let proof_manifest_id = manifest_id.clone();
    let proof = thread::spawn(move || {
        proof_backend.prove_pdp_samples(&proof_manifest_id, &first_pdp_sample())
    });
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("proof read opened the chunk");
    let mut mutated = fs::read(&chunk.path).expect("read chunk for mutation");
    mutated[0] ^= 0x80;
    fs::write(&chunk.path, mutated).expect("mutate opened chunk");
    release_tx.send(()).expect("release proof read");
    assert!(matches!(
        proof.join().expect("proof worker joins"),
        Err(StorageError::PdpWitness { .. })
    ));
}

#[test]
fn pdp_proof_io_lease_blocks_concurrent_eviction() {
    let _serial = CHUNK_READ_TEST_SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = vec![0x4C; 32_768];
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, &payload, 0xF5);
    let backend = Arc::new(backend);
    let chunk = backend
        .manifest(&manifest_id)
        .and_then(|stored| stored.chunk(0).cloned())
        .expect("stored chunk");
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    *CHUNK_READ_TEST_HOOK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ChunkReadTestHook {
        path: chunk.path,
        entered: entered_tx,
        release: release_rx,
    });
    let proof_backend = Arc::clone(&backend);
    let proof_manifest_id = manifest_id.clone();
    let proof = thread::spawn(move || {
        proof_backend.prove_pdp_samples(&proof_manifest_id, &first_pdp_sample())
    });
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("proof holds manifest I/O lease");

    let (evicted_tx, evicted_rx) = mpsc::channel();
    let evict_backend = Arc::clone(&backend);
    let evict_manifest_id = manifest_id.clone();
    let eviction = thread::spawn(move || {
        evicted_tx
            .send(evict_backend.evict_manifest(&evict_manifest_id))
            .expect("send eviction result");
    });
    assert!(matches!(
        evicted_rx.recv_timeout(Duration::from_millis(50)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    release_tx.send(()).expect("release proof read");
    assert_eq!(
        proof
            .join()
            .expect("proof worker joins")
            .expect("proof completes")
            .len(),
        1
    );
    assert_eq!(
        evicted_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("eviction completes")
            .expect("eviction succeeds"),
        payload.len() as u64
    );
    eviction.join().expect("eviction worker joins");
    assert!(backend.manifest(&manifest_id).is_none());
    assert_eq!(backend.pdp_tree_memory_bytes(), 0);
}

#[test]
fn restart_rehydrates_manifest_index() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"Persistent storage test payload";
    let (cfg, backend, plan, _manifest, manifest_id) = ingest_default_payload(&temp_dir, payload);
    drop(backend);

    let backend_reloaded = StorageBackend::new(cfg).expect("reloaded backend");
    let stored = backend_reloaded
        .manifest(&manifest_id)
        .expect("manifest restored");
    assert_eq!(stored.content_length(), plan.content_length);

    let bytes = backend_reloaded
        .read_payload_range(&manifest_id, 0, payload.len())
        .expect("read after restart");
    assert_eq!(bytes, payload);
}

#[test]
fn restart_rejects_same_length_chunk_corruption() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"restart integrity verification";
    let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC1);
    let chunk_path = backend
        .manifest(&manifest_id)
        .and_then(|stored| stored.chunk(0).map(|chunk| chunk.path.clone()))
        .expect("chunk path");
    drop(backend);
    let mut corrupted = payload.to_vec();
    corrupted[0] ^= 0x01;
    fs::write(&chunk_path, corrupted).expect("corrupt chunk");

    assert_corrupt_storage_state(config);
}

#[test]
fn restart_rejects_unsupported_index_version_and_duplicate_ids() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"index validation payload";
    let (config, backend, _) = ingest_test_payload(&temp_dir, payload, 0xC2);
    let index_path = backend.index_path.clone();
    drop(backend);
    let bytes = fs::read(&index_path).expect("read index");
    let mut index: ManifestIndex = norito::decode_from_bytes(&bytes).expect("decode index");
    index.version = INDEX_VERSION_V1 + 1;
    fs::write(&index_path, norito::to_bytes(&index).expect("encode index"))
        .expect("write unsupported index");
    assert!(matches!(
        StorageBackend::new(config.clone()),
        Err(StorageError::UnsupportedIndexVersion { .. })
    ));

    index.version = INDEX_VERSION_V1;
    index.entries.push(index.entries[0].clone());
    fs::write(
        &index_path,
        norito::to_bytes(&index).expect("encode duplicate index"),
    )
    .expect("write duplicate index");
    assert_corrupt_storage_state(config);
}

#[test]
fn restart_rejects_noncanonical_compressed_index() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"canonical index encoding";
    let (config, backend, _) = ingest_test_payload(&temp_dir, payload, 0xC9);
    let index_path = backend.index_path.clone();
    let bytes = fs::read(&index_path).expect("read index");
    let index: ManifestIndex = norito::decode_from_bytes(&bytes).expect("decode index");
    let compressed =
        norito::to_compressed_bytes(&index, Some(norito::CompressionConfig::default()))
            .expect("encode compressed index");
    assert_ne!(compressed, bytes, "compressed form must be noncanonical");
    drop(backend);
    fs::write(&index_path, compressed).expect("write compressed index");

    assert_corrupt_storage_state(config);
}

#[test]
fn storage_decode_limits_bound_all_resource_dimensions() {
    let limits = storage_decode_limits(1_024);
    assert_eq!(limits.max_sequence_elements(), 1_024);
    assert_eq!(limits.max_field_bytes(), 1_024);
    assert_eq!(limits.max_total_elements(), 1_024);
    assert_eq!(limits.max_total_allocated_bytes(), 4_096);
    assert_eq!(limits.max_nesting_depth(), 64);
}

#[test]
fn restart_rejects_manifest_id_path_traversal() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"manifest id containment";
    let (config, backend, _) = ingest_test_payload(&temp_dir, payload, 0xC3);
    let index_path = backend.index_path.clone();
    drop(backend);
    let bytes = fs::read(&index_path).expect("read index");
    let mut index: ManifestIndex = norito::decode_from_bytes(&bytes).expect("decode index");
    index.entries[0].manifest_id = "../outside".to_string();
    fs::write(&index_path, norito::to_bytes(&index).expect("encode index"))
        .expect("write traversing index");

    assert_corrupt_storage_state(config);
}

#[test]
fn restart_rejects_chunk_filename_traversal() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"chunk metadata containment";
    let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC4);
    let metadata_path = backend
        .manifests_dir
        .join(manifest_id)
        .join(METADATA_FILE_NAME);
    drop(backend);
    let bytes = fs::read(&metadata_path).expect("read metadata");
    let mut record: StoredManifestRecord =
        norito::decode_from_bytes(&bytes).expect("decode metadata");
    record.chunk_files[0].file_name = "../../outside.bin".to_string();
    fs::write(
        &metadata_path,
        norito::to_bytes(&record).expect("encode metadata"),
    )
    .expect("write traversing metadata");

    assert_corrupt_storage_state(config);
}

#[test]
fn restart_rejects_nonportable_logical_file_paths() {
    for component in [".", "..", "nested/name", "windows\\name", "line\nbreak"] {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"logical path containment";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC6);
        let metadata_path = backend
            .manifests_dir
            .join(manifest_id)
            .join(METADATA_FILE_NAME);
        drop(backend);
        let bytes = fs::read(&metadata_path).expect("read metadata");
        let mut record: StoredManifestRecord =
            norito::decode_from_bytes(&bytes).expect("decode metadata");
        record.files[0].path = vec![component.to_string()];
        fs::write(
            &metadata_path,
            norito::to_bytes(&record).expect("encode metadata"),
        )
        .expect("write invalid metadata");

        assert!(
            matches!(
                StorageBackend::new(config),
                Err(StorageError::CorruptStorageState { .. })
            ),
            "component {component:?} must be rejected"
        );
    }
}

#[cfg(unix)]
#[test]
fn restart_rejects_symlinked_manifest_artifacts() {
    use std::os::unix::fs::symlink;

    for artifact_name in [MANIFEST_FILE_NAME, METADATA_FILE_NAME] {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"symlinked storage metadata";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC7);
        let artifact_path = backend.manifests_dir.join(manifest_id).join(artifact_name);
        let replacement_path = canonical_temp_path(&temp_dir).join(artifact_name);
        fs::copy(&artifact_path, &replacement_path).expect("copy artifact");
        drop(backend);
        fs::remove_file(&artifact_path).expect("remove artifact");
        symlink(&replacement_path, &artifact_path).expect("install symlink");

        assert!(
            StorageBackend::new(config).is_err(),
            "symlinked {artifact_name} must be rejected"
        );
    }
}
