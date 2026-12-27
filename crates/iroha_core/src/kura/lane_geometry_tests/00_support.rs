use super::*;
use crate::{
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_config::{
    base::WithOrigin,
    kura::FsyncMode,
    parameters::{
        actual::{Kura as KuraConfig, LaneConfig as RuntimeLaneConfig},
        defaults::kura::{BLOCKS_IN_MEMORY, FSYNC_INTERVAL, MAX_DISK_USAGE_BYTES},
    },
};
use iroha_data_model::nexus::{
    LaneCatalog, LaneConfig as ModelLaneConfig, LaneLifecycleParameterV1,
};
use iroha_primitives::nonzero;
use std::{
    collections::BTreeMap,
    fs,
    num::NonZeroU32,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir as RawTempDir;
fn test_network_id(label: &[u8]) -> iroha_data_model::NetworkId {
    iroha_data_model::NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new(label),
    ))
}

/// Explicit network used by the structural geometry and canonical-storage fixtures.
fn geometry_fixture_network_id() -> iroha_data_model::NetworkId {
    crate::kura::tests::native_storage_network_id()
}

fn seed_geometry_file(path: &Path, bytes: &[u8]) {
    // Pass private-file admission even for impostors so the test exercises
    // the specific identity, absence or content check under examination.
    #[cfg(windows)]
    {
        let identity = native_private_geometry_fixture(path, bytes);
        assert_eq!(native_private_geometry_identity(path), identity);
    }
    #[cfg(not(windows))]
    fs::write(path, bytes).unwrap();
    assert_eq!(fs::read(path).unwrap(), bytes);
}

/// Snapshot every physical entry without following links, for refusal/no-write assertions.
fn native_observation_tree(
    root: &std::path::Path,
) -> BTreeMap<std::path::PathBuf, Option<Vec<u8>>> {
    fn visit(
        root: &std::path::Path,
        directory: &std::path::Path,
        result: &mut BTreeMap<std::path::PathBuf, Option<Vec<u8>>>,
    ) {
        if !directory.exists() {
            return;
        }
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let metadata = iroha_fs::FileMetadata::symlink_metadata(&path).unwrap();
            let bytes = metadata
                .is_file()
                .then(|| crate::unit_test_support::read_fixture_extent(&path, &metadata));
            result.insert(path.strip_prefix(root).unwrap().to_owned(), bytes);
            if metadata.is_dir() {
                visit(root, &path, result);
            }
        }
    }
    let mut result = BTreeMap::new();
    visit(root, root, &mut result);
    result
}

#[cfg(windows)]
#[test]
fn native_geometry_snapshot_preserves_locked_empty_files_and_refuses_locked_content() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join(crate::kura::STORE_ROOT_LOCK_FILE_NAME);
    let mut owner = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    owner.try_lock().unwrap();
    let competitor = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let expected = BTreeMap::from([(
        PathBuf::from(crate::kura::STORE_ROOT_LOCK_FILE_NAME),
        Some(Vec::new()),
    )]);
    assert_eq!(native_observation_tree(temp.path()), expected);
    assert!(matches!(
        competitor.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));

    owner.write_all(b"locked evidence").unwrap();
    owner.sync_all().unwrap();
    assert_eq!(fs::read(&path).unwrap_err().raw_os_error(), Some(33));
    assert!(std::panic::catch_unwind(|| native_observation_tree(temp.path())).is_err());
    assert!(matches!(
        competitor.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    drop(owner);
    assert_eq!(fs::read(path).unwrap(), b"locked evidence");
}
