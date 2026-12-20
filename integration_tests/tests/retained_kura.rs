//! Offline Kura journal, lane frame and anchor checks on temporary local storage.
use std::{
    collections::BTreeMap,
    fs,
    num::{NonZeroU64, NonZeroUsize},
    path::{Path, PathBuf},
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_config::{
    base::WithOrigin,
    kura::FsyncMode,
    parameters::{
        actual::{Kura as KuraConfig, LaneConfig as ActualLaneConfig},
        defaults,
    },
};
use iroha_core::{
    kura::{BlockIndex, BlockStore, Kura},
    sumeragi::lanes::AnchorView,
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    block::{BlockHeader, decode_framed_signed_block},
    nexus::LaneCatalog,
};

const MAX_RETAINED_HEIGHT: u64 = 128;
const MAX_EVIDENCE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
struct RetainedHistory {
    blocks: Vec<Vec<u8>>,
}

impl AnchorView for RetainedHistory {
    fn applied_hash(&self, height: u64) -> Option<HashOf<BlockHeader>> {
        let index = usize::try_from(height).ok()?.checked_sub(1)?;
        Some(
            decode_framed_signed_block(self.blocks.get(index)?)
                .ok()?
                .hash(),
        )
    }
    fn creation_time_ms(
        &self,
        height: u64,
    ) -> Result<Option<u64>, iroha_core::execution_attempt::ExecutionAttemptError<std::io::Error>>
    {
        let Some(index) = usize::try_from(height)
            .ok()
            .and_then(|height| height.checked_sub(1))
        else {
            return Ok(None);
        };
        let Some(wire) = self.blocks.get(index) else {
            return Ok(None);
        };
        let block = decode_framed_signed_block(wire)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let timestamp = u64::try_from(block.header().creation_time().as_millis())
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        Ok(Some(timestamp))
    }
}

#[test]
fn retained_anchor_time_distinguishes_absent_frames_from_invalid_retained_bytes() {
    let empty = RetainedHistory { blocks: Vec::new() };
    assert_eq!(empty.creation_time_ms(0).unwrap(), None);
    assert_eq!(empty.creation_time_ms(1).unwrap(), None);
    let malformed = RetainedHistory {
        blocks: vec![vec![0xff]],
    };
    let error = malformed
        .creation_time_ms(1)
        .expect_err("invalid retained bytes are not an absent anchor");
    assert!(
        matches!(error, iroha_core::execution_attempt::ExecutionAttemptError::Rejected(error)
        if error.kind() == std::io::ErrorKind::InvalidData)
    );
    let key = KeyPair::try_from_seed(vec![0x46; 32], Algorithm::Ed25519).unwrap();
    let block = iroha_data_model::block::builder::BlockBuilder::new(BlockHeader::new(
        NonZeroU64::new(1).unwrap(),
        None,
        None,
        7,
        0,
    ))
    .build_with_signature(0, key.private_key());
    let retained = RetainedHistory {
        blocks: vec![block.encode_wire().unwrap()],
    };
    assert_eq!(retained.applied_hash(1), Some(block.hash()));
    assert_eq!(retained.applied_hash(2), None);
    assert_eq!(retained.creation_time_ms(1).unwrap(), Some(7));
    assert_eq!(retained.creation_time_ms(2).unwrap(), None);
}

struct RetainedLaneFrame {
    source: iroha_fs::RetainedFile,
    snapshot: iroha_fs::FileSnapshot,
    bytes: Vec<u8>,
}

impl RetainedLaneFrame {
    fn read(path: &Path, total: &mut u64) -> Result<Self> {
        let source = iroha_fs::RetainedFile::open_regular(path)
            .wrap_err("native lane frame is not a bounded regular file")?;
        let snapshot = source.snapshot()?;
        let length = source.file().metadata()?.len();
        ensure!(
            length <= MAX_EVIDENCE_BYTES,
            "native lane frame is not a bounded regular file"
        );
        let next = total
            .checked_add(length)
            .ok_or_else(|| eyre!("native lane evidence size overflow"))?;
        ensure!(
            next <= MAX_EVIDENCE_BYTES,
            "native lane evidence exceeds fixture budget"
        );
        let length = usize::try_from(length)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length)?;
        bytes.resize(length, 0);
        iroha_fs::read_exact_at(source.file(), &mut bytes, 0)?;
        ensure!(
            source.snapshot()? == snapshot,
            "native lane frame changed during read-only inspection"
        );
        *total = next;
        Ok(Self {
            source,
            snapshot,
            bytes,
        })
    }

    fn finish(self, path: &Path) -> Result<Vec<u8>> {
        ensure!(
            iroha_fs::read_regular(path, self.bytes.len())?.as_slice() == self.bytes
                && self.source.snapshot()? == self.snapshot,
            "native lane frame changed during read-only inspection"
        );
        Ok(self.bytes)
    }
}

#[test]
fn retained_lane_frame_requires_the_bounded_original() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory
        .path()
        .canonicalize()?
        .join("00000000000000000001.frame");
    let mut total = MAX_EVIDENCE_BYTES - 3;
    assert!(RetainedLaneFrame::read(&path, &mut total).is_err());
    assert!(!path.exists());
    fs::write(&path, b"abc")?;
    assert_eq!(
        RetainedLaneFrame::read(&path, &mut total)?.finish(&path)?,
        b"abc"
    );
    assert_eq!(total, MAX_EVIDENCE_BYTES);
    assert!(RetainedLaneFrame::read(&path, &mut total).is_err());
    assert_eq!(total, MAX_EVIDENCE_BYTES);
    #[cfg(unix)]
    {
        let original = RetainedLaneFrame::read(&path, &mut 0)?;
        fs::rename(&path, path.with_extension("moved"))?;
        fs::write(&path, b"abc")?;
        assert!(original.finish(&path).is_err());
    }
    Ok(())
}

fn inspection_fingerprint(blocks_dir: &Path) -> Result<BTreeMap<PathBuf, (u64, Hash)>> {
    let mut fingerprint = BTreeMap::new();
    let mut total = 0_u64;
    for relative in [
        "blocks.data",
        "blocks.index",
        "blocks.hashes",
        "blocks.count.norito",
    ] {
        let path = blocks_dir.join(relative);
        let metadata = fs::symlink_metadata(&path)?;
        ensure!(
            metadata.is_file(),
            "inspection evidence must be a regular file"
        );
        total = total
            .checked_add(metadata.len())
            .ok_or_else(|| eyre!("inspection size overflow"))?;
        ensure!(
            total <= MAX_EVIDENCE_BYTES,
            "inspection evidence exceeds fixture budget"
        );
        let bytes = iroha_fs::read_regular(&path, usize::try_from(metadata.len())?)?;
        ensure!(
            u64::try_from(bytes.len())? == metadata.len(),
            "inspection evidence size changed while reading"
        );
        fingerprint.insert(
            PathBuf::from(relative),
            (metadata.len(), Hash::new(bytes.as_slice())),
        );
    }
    Ok(fingerprint)
}

#[test]
fn retained_fingerprint_binds_published_marker() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let mut store = BlockStore::new(&root);
    store.create_files_if_they_do_not_exist()?;
    drop(store);
    let marker = root.join("blocks.count.norito");
    let before = inspection_fingerprint(&root)?;
    let mut bytes = fs::read(&marker)?;
    bytes[0] ^= 1;
    fs::write(&marker, bytes)?;
    assert_ne!(inspection_fingerprint(&root)?, before);
    fs::remove_file(&marker)?;
    assert!(inspection_fingerprint(&root).is_err());
    assert!(!marker.exists());
    Ok(())
}

fn read_retained_prefix(kura: &Kura, prefix: u64) -> Result<RetainedHistory> {
    ensure!(
        (1..=MAX_RETAINED_HEIGHT).contains(&prefix),
        "retained prefix exceeds fixture bound"
    );
    let mut store = BlockStore::open_read_only(Kura::canonical_storage_path(&kura.store_root()))?;
    let mut blocks = Vec::new();
    let mut total = 0_u64;
    for height in 1..=prefix {
        // Fast startup checks the published tip. Verify each earlier block
        // against its own durable hash slot as well.
        let slot = NonZeroUsize::try_from(usize::try_from(height)?)?;
        let durable = kura
            .get_durable_block_hash(slot)
            .ok_or_else(|| eyre!("missing durable block hash at {height}"))?;
        let mut index = [BlockIndex::default()];
        store.read_block_indices(height - 1, &mut index)?;
        ensure!(
            index[0].length > 0 && index[0].length <= MAX_EVIDENCE_BYTES,
            "missing/oversized retained block body at {height}"
        );
        total = total
            .checked_add(index[0].length)
            .ok_or_else(|| eyre!("evidence size overflow"))?;
        ensure!(
            total <= MAX_EVIDENCE_BYTES,
            "retained evidence exceeds fixture budget"
        );
        let wire = store.block_bytes(index[0].start, index[0].length)?.to_vec();
        let block = decode_framed_signed_block(&wire)?;
        ensure!(
            block.header().height().get() == height,
            "stored block height mismatch"
        );
        ensure!(
            block.hash() == durable,
            "durable block hash mismatch at {height}"
        );
        blocks.push(wire);
    }
    Ok(RetainedHistory { blocks })
}

fn inspection_config(store_root: PathBuf) -> KuraConfig {
    // Inspection ONLY. Fast opens existing journals without repair or writes;
    // its existing store-root lock is O_RDWR/create(false), never initialized.
    KuraConfig {
        init_mode: iroha_config::kura::InitMode::Fast,
        store_dir: WithOrigin::inline(store_root),
        max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
        blocks_in_memory: NonZeroUsize::new(2).expect("nonzero"),
        history_checkpoint_cache_capacity: defaults::kura::HISTORY_CHECKPOINT_CACHE_CAPACITY,
        debug_output_new_blocks: false,
        fsync_mode: FsyncMode::Batched,
        fsync_interval: defaults::kura::FSYNC_INTERVAL,

        native_context_archive_max_bytes: defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
        block_hash_history_bytes:
            iroha_config::parameters::defaults::kura::BLOCK_HASH_HISTORY_BYTES,
        transaction_history_bytes:
            iroha_config::parameters::defaults::kura::TRANSACTION_HISTORY_BYTES,
        membership_storage: defaults::kura::MEMBERSHIP_STORAGE_POLICY,
        fastpq_artifacts: iroha_config::parameters::defaults::kura::FASTPQ_ARTIFACT_POLICY,
    }
}

#[test]
fn retained_prefix_checks_earlier_hash_slots_without_promoting_a_suffix() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let catalog = LaneCatalog::default();
    let lanes = ActualLaneConfig::from_catalog(&catalog);
    let config = inspection_config(root.clone());
    let mut initial = config.clone();
    initial.init_mode = iroha_config::kura::InitMode::Strict;
    drop(Kura::new_with_configured_lane_catalog(
        &initial, &lanes, &catalog,
    )?);
    let blocks_dir = Kura::canonical_storage_path(&root);
    let key = KeyPair::try_from_seed(vec![0x46; 32], Algorithm::Ed25519).unwrap();
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist()?;
    let marker_path = blocks_dir.join("blocks.count.norito");
    let mut marker = Vec::new();
    let mut parent = None;
    for height in 1..=3 {
        let block = iroha_data_model::block::builder::BlockBuilder::new(BlockHeader::new(
            NonZeroU64::new(height).unwrap(),
            parent,
            None,
            height,
            0,
        ))
        .build_with_signature(0, key.private_key());
        parent = Some(block.hash());
        store.append_block_to_chain(&block)?;
        if height == 2 {
            marker = fs::read(&marker_path)?;
        }
    }
    drop(store);
    // All three physical journals contain the third carrier, but the last
    // published boundary in this offline fixture still names the second.
    fs::write(&marker_path, marker)?;
    assert_eq!(
        BlockStore::open_read_only(&blocks_dir)?.read_index_count()?,
        3
    );
    let before = inspection_fingerprint(&blocks_dir)?;
    let (kura, _) = Kura::new_with_configured_lane_catalog(&config, &lanes, &catalog)?;
    assert_eq!(kura.exact_durable_blocks_count()?, 2);
    assert_eq!(read_retained_prefix(&kura, 2)?.blocks.len(), 2);
    let error = read_retained_prefix(&kura, 3).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("missing durable block hash at 3")
    );
    drop(kura);
    assert_eq!(before, inspection_fingerprint(&blocks_dir)?);
    let hashes_path = blocks_dir.join("blocks.hashes");
    let mut hashes = fs::read(&hashes_path)?;
    hashes[0] ^= 1;
    fs::write(&hashes_path, &hashes)?;
    let (kura, _) = Kura::new_with_configured_lane_catalog(&config, &lanes, &catalog)?;
    assert_eq!(kura.exact_durable_blocks_count()?, 2);
    let error = read_retained_prefix(&kura, 2).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("durable block hash mismatch at 1")
    );
    Ok(())
}
