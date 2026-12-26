use super::*;
use blake3;
use sorafs_car::{CarPlanError, CarWriter, FileEntry, compute_chunk_plan_digest_sha3};
use sorafs_manifest::{DagCodecId, ManifestBuilder, PinPolicy};
use std::{
    fs,
    io::{self, Cursor, Read},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use tempfile::TempDir;
#[cfg(unix)]
#[test]
fn store_opens_reject_symlinks_in_every_component() {
    let temporary = tempfile::tempdir().unwrap();
    let root = canonical_temp_path(&temporary);
    let original = root.join("original/payload");
    write_atomic(&original, b"original").unwrap();
    let leaf_alias = root.join("leaf-alias");
    let parent_alias = root.join("parent-alias");
    std::os::unix::fs::symlink(&original, &leaf_alias).unwrap();
    std::os::unix::fs::symlink(root.join("original"), &parent_alias).unwrap();
    for redirected in [leaf_alias, parent_alias.join("payload")] {
        assert!(read_bounded_regular_file(&redirected, 8).is_err());
        assert!(write_atomic(&redirected, b"changed!").is_err());
        assert_eq!(fs::read(&original).unwrap(), b"original");
    }
    assert_eq!(
        read_bounded_regular_file(&original, 8).unwrap(),
        b"original"
    );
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
/// Every index file with its content.
fn index_snapshot(backend: &StorageBackend) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(&backend.index_dir)
        .expect("read the index directory")
        .map(|file| {
            let path = file.expect("index file").path();
            let bytes = fs::read(&path).expect("read index file");
            (path, bytes)
        })
        .collect()
}
/// The index file of a store whose manifests all belong to one.
fn only_index_file(backend: &StorageBackend) -> PathBuf {
    let mut files = index_snapshot(backend).into_keys();
    let file = files.next().expect("an index file");
    assert!(files.next().is_none(), "one index file only");
    file
}
fn write_empty_index(path: &Path) {
    let bytes = norito::encode_canonical(&ManifestIndex::default()).expect("encode empty index");
    write_atomic(path, &bytes).expect("write empty index file");
}
fn rewrite_manifest_index(backend: &StorageBackend, mutate: impl FnOnce(&mut ManifestIndex)) {
    rewrite_index_file(&only_index_file(backend), mutate);
}
fn rewrite_index_file(path: &Path, mutate: impl FnOnce(&mut ManifestIndex)) {
    let bytes = fs::read(path).expect("read manifest index");
    let mut index: ManifestIndex =
        norito::decode_from_bytes(&bytes).expect("decode manifest index");
    mutate(&mut index);
    fs::write(
        path,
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
    for file in fs::read_dir(config.data_dir().join(INDEX_DIR_NAME)).expect("index directory") {
        write_empty_index(&file.expect("index file").path());
    }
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
    OwnerDirectory::open(temp_dir.path())
        .expect("retain fixture root")
        .write_atomic(
            "lock-target",
            b"must remain untouched",
            PublishMode::CreateNew,
        )
        .expect("create private lock original");
    let lock_path = config.data_dir().join(STORAGE_LOCK_FILE_NAME);
    fs::hard_link(&target, &lock_path).expect("create storage lock hard link");
    assert!(matches!(
        StorageBackend::new(config.clone()),
        Err(StorageError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied
    ));
    assert_eq!(
        fs::read(&target).expect("read target"),
        b"must remain untouched"
    );
    assert_eq!(
        fs::read(&lock_path).expect("read lock alias"),
        b"must remain untouched"
    );
    fs::remove_file(&target).expect("remove the extra alias");
    let _owner = StorageBackend::new(config).expect("single original lock is now admissible");
    assert_eq!(
        fs::read(&lock_path).expect("read admitted original"),
        b"must remain untouched"
    );
}
