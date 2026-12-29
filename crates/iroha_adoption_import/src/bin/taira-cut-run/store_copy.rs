//! The lock on the seat's own block store, and the private copy that the run works on.
//!
//! No step before `finish store` writes a block into the seat's store. It stays exactly as the
//! old release left it, so the old release can start from it again while rollback is allowed.

use super::{Path, Result};
use iroha_core::kura::{BlockIndex, BlockStore};
use iroha_data_model::{
    block::decode_framed_signed_block, sumeragi_finality::MAX_FINALITY_BLOCK_BYTES,
};
use iroha_fs::PrivateDirectory;
use std::{collections::BTreeMap, fs, io::ErrorKind, path::PathBuf};
use tempfile::TempDir;

/// The node takes the same lock on the same file.
const LOCK_FILE: &str = ".kura.lock";
/// Bytes per block in the hash journal of a block store.
const HASH_BYTES: u64 = 32;
/// Bytes per block in its index: where the block begins, and its length.
const INDEX_BYTES: u64 = 16;
/// Names the last block that was written completely. The opening of a copy checks what is in it.
const COUNT: &str = "blocks.count.norito";
/// What a killed release leaves in `blocks/canonical` in the middle of a write.
const UNFINISHED: [&str; 2] = [
    "da_block_rewrite_stage.norito",
    "eviction_compaction_stage.norito",
];
/// Every private copy has a name with this start.
pub(super) const COPY_PREFIX: &str = "store-";
/// Room for the new blocks, the State files and the log of the run.
pub(super) const RESERVE: u64 = 2 << 30;
/// Largest stored block that is read back from a copy.
const BLOCK_LIMIT: u64 = MAX_FINALITY_BLOCK_BYTES as u64;

/// The stopped store of this seat. No node can open it while this value lives.
#[derive(Debug)]
pub(super) struct StoppedStore {
    root: PathBuf,
    /// Height of the last old block.
    last: u64,
    _lock: fs::File,
}

impl StoppedStore {
    /// Lock the store and require that it ends exactly at `last`.
    ///
    /// `finish store` does not use this: the functions of the append take the same lock.
    pub(super) fn open(root: &Path, last: u64) -> Result<Self> {
        let root = root
            .canonicalize()
            .map_err(|error| format!("cannot open STORE: {error}"))?;
        let stopped = Self {
            _lock: lock(&root)?,
            root,
            last,
        };
        let journal = stopped.root.join("blocks/canonical/blocks.hashes");
        let length = journal
            .symlink_metadata()
            .ok()
            .filter(fs::Metadata::is_file)
            .map(|found| found.len())
            .ok_or("STORE is no block store: it has no blocks/canonical/blocks.hashes")?;
        if last.checked_mul(HASH_BYTES) != Some(length) {
            return Err(format!(
                "STORE does not end at the last old block {last}. The old release must stop \
                 exactly there on every seat"
            )
            .into());
        }
        Ok(stopped)
    }

    /// Refuse a store that the old release left in the middle of a write.
    ///
    /// The private copy repairs itself when it is opened, so no trial shows this. `finish store`
    /// repairs nothing: it adds the new blocks only to files that end exactly with the last old
    /// one. The old release could complete its write, but after the order nobody may start it.
    pub(super) fn require_complete(&self) -> Result<()> {
        let folder = self.root.join("blocks/canonical");
        let absent = |name: &str| {
            matches!(
                folder.join(name).symlink_metadata(),
                Err(error) if error.kind() == ErrorKind::NotFound
            )
        };
        let reason = if let Some(name) = UNFINISHED.iter().find(|name| !absent(name)) {
            format!("blocks/canonical holds {name}, which is an unfinished write")
        } else if absent(COUNT) {
            format!("blocks/canonical has no {COUNT}")
        } else if self
            .ends_with_last(&folder)
            .map_err(|error| format!("cannot read the index of STORE: {error}"))?
        {
            return Ok(());
        } else {
            format!(
                "blocks.index or blocks.data does not end with the last old block {}",
                self.last
            )
        };
        Err(format!(
            "STORE is not complete: {reason}. `finish store` would refuse it when the old \
             release can no longer repair it. Start the old release on this seat alone and stop \
             it again, so that it completes the write and makes no block"
        )
        .into())
    }

    /// The size of a private copy.
    pub(super) fn bytes(&self) -> Result<u64> {
        size(&self.root).map_err(|error| format!("cannot read STORE: {error}").into())
    }

    /// Whether index and data have the last old block at their end, and nothing after it.
    fn ends_with_last(&self, folder: &Path) -> Result<bool> {
        let length = |name: &str| -> std::io::Result<u64> {
            Ok(folder.join(name).symlink_metadata()?.len())
        };
        if self.last.checked_mul(INDEX_BYTES) != Some(length("blocks.index")?) {
            return Ok(false);
        }
        let mut index = [BlockIndex::default()];
        BlockStore::open_read_only(folder)?
            .read_block_indices(self.last.saturating_sub(1), &mut index)?;
        // A block that was moved out of the file has the largest number as its beginning.
        let [last] = index;
        Ok(last.start.checked_add(last.length) == Some(length("blocks.data")?))
    }

    /// Copy the store into a new private folder of `run`.
    ///
    /// The name is random, but no output of the program contains it. A killed program leaves
    /// the copy behind, and the next `vote` reads the blocks after A from it.
    pub(super) fn copy(&self, run: &Path) -> Result<TempDir> {
        self.copy_if(run, |run| Ok(run.available_bytes()?))
    }

    /// [`Self::copy`], with the free bytes of the disk as a function. A test cannot fill a disk.
    pub(super) fn copy_if(
        &self,
        run: &Path,
        free: impl FnOnce(&PrivateDirectory) -> Result<u64>,
    ) -> Result<TempDir> {
        let size = self.bytes()?;
        let free = free(&PrivateDirectory::open(run)?)?;
        if let Err(refused) = require_space(free, size) {
            // Nobody has looked into RUN/pair here, so no block counts as held.
            let mut lines = vec![refused.to_string()];
            lines.extend(old_copies(copies(run)?, self.last, |_| false));
            return Err(lines.join(". ").into());
        }
        let copy = tempfile::Builder::new()
            .prefix(COPY_PREFIX)
            .tempdir_in(run)
            .map_err(|error| format!("cannot make the private copy in RUN: {error}"))?;
        tree(&self.root, copy.path(), true)
            .map_err(|error| format!("cannot copy STORE into RUN: {error}"))?;
        Ok(copy)
    }
}

/// Refuse a copy that would fill the disk. The four seats and their signing records can share it.
pub(super) fn require_space(free: u64, copy: u64) -> Result<()> {
    if copy
        .checked_add(RESERVE)
        .is_some_and(|needed| needed <= free)
    {
        return Ok(());
    }
    Err(format!(
        "the disk of RUN has {} MiB free. The private copy of STORE needs {} MiB, and {} MiB must \
         stay free. Nothing was copied",
        free >> 20,
        copy >> 20,
        RESERVE >> 20
    )
    .into())
}

/// The bytes of all files below a folder.
pub(super) fn size(folder: &Path) -> std::io::Result<u64> {
    let mut sum = 0_u64;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let found = entry.metadata()?;
        sum = sum.saturating_add(if found.is_dir() {
            size(&entry.path())?
        } else {
            found.len()
        });
    }
    Ok(sum)
}

/// The blocks A+1 and A+2 that earlier, killed programs left in their copies, by height.
///
/// This only reads. A block that cannot be read is left out: the other seats still have it.
/// Nothing here is trusted, because the caller verifies the certificate of each block.
pub(super) fn blocks_after(run: &Path, archived: u64) -> Result<BTreeMap<u64, Vec<u8>>> {
    let mut found = BTreeMap::new();
    for copy in copies(run)? {
        for (height, frame) in new_blocks(&copy, archived).unwrap_or_default() {
            found.entry(height).or_insert(frame);
        }
    }
    Ok(found)
}

/// The readable blocks A+1 and A+2 of one copy. `None` if the copy itself is not readable.
fn new_blocks(copy: &Path, archived: u64) -> Option<Vec<(u64, Vec<u8>)>> {
    let mut store = BlockStore::open_read_only(copy.join("blocks/canonical")).ok()?;
    let mut found = Vec::new();
    for height in [archived + 1, archived + 2] {
        if let Some(frame) = frame(&mut store, height) {
            found.push((height, frame));
        }
    }
    Some(found)
}

/// What an operator may do with the old copies in RUN. Every start leaves one if it is killed, and
/// this program deletes none.
///
/// `held` says whether RUN/pair holds the new block of a height. A copy can be the only place of a
/// block that this seat has, so only a readable copy without such a block may go.
pub(super) fn old_copies(
    copies: Vec<PathBuf>,
    archived: u64,
    held: impl Fn(u64) -> bool,
) -> Vec<String> {
    let (free, kept): (Vec<PathBuf>, Vec<PathBuf>) = copies.into_iter().partition(|copy| {
        new_blocks(copy, archived)
            .is_some_and(|found| found.iter().all(|(height, _)| held(*height)))
    });
    let names = |copies: &[PathBuf]| {
        let names: Vec<String> = copies
            .iter()
            .map(|copy| copy.display().to_string())
            .collect();
        names.join(", ")
    };
    let mut lines = Vec::new();
    if !free.is_empty() {
        lines.push(format!(
            "Old copies of STORE that stopped programs left in RUN: {}. None holds a new block \
             that is missing in RUN/pair. You may delete these folders while no `check` and no \
             `vote` of this seat runs. This program deletes nothing",
            names(&free)
        ));
    }
    if !kept.is_empty() {
        lines.push(format!(
            "Old copies in RUN with a new block that RUN/pair does not hold, or not readable: {}. \
             Delete none of these. Move one only if RUN/pair holds the files of both new heights",
            names(&kept)
        ));
    }
    lines
}

/// The private copies that killed programs left in `run`.
pub(super) fn copies(run: &Path) -> Result<Vec<PathBuf>> {
    let mut copies = Vec::new();
    for entry in fs::read_dir(run)? {
        let entry = entry?;
        let named = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(COPY_PREFIX));
        if named && entry.file_type()?.is_dir() {
            copies.push(entry.path());
        }
    }
    copies.sort();
    Ok(copies)
}

/// The complete frame of one height, or nothing. The index counts from zero.
fn frame(store: &mut BlockStore, height: u64) -> Option<Vec<u8>> {
    if store.read_index_count().ok()? < height {
        return None;
    }
    let mut index = [BlockIndex::default()];
    store
        .read_block_indices(height.checked_sub(1)?, &mut index)
        .ok()?;
    let [BlockIndex { start, length }] = index;
    if !(1..=BLOCK_LIMIT).contains(&length) {
        return None;
    }
    let mut bytes = vec![0; usize::try_from(length).ok()?];
    store.read_block_data(start, &mut bytes).ok()?;
    decode_framed_signed_block(&bytes)
        .is_ok_and(|block| block.header().height().get() == height)
        .then_some(bytes)
}

/// Refuse a folder whose files end with the host, or with a container.
///
/// RUN holds the final blocks and a mark, and BOARD the order. All four seats are on one host, so
/// one restart would take them from all four.
#[cfg(target_os = "linux")]
pub(super) fn require_lasting(name: &str, folder: &Path) -> Result<()> {
    let found = rustix::fs::statfs(folder)
        .map_err(|error| format!("cannot look at the file system of {name}: {error}"))?;
    match volatile(found.f_type as u64) {
        None => Ok(()),
        Some(kind) => Err(format!(
            "{name} is on a file system of the kind {kind}, which loses its files when the host \
             or its container starts again. Use a folder on a real disk, never `/tmp`, `/run` or \
             `/dev/shm`. Nothing was signed"
        )
        .into()),
    }
}

// The seats run Linux, and `vote` refuses every other system.
#[cfg(not(target_os = "linux"))]
#[allow(clippy::unnecessary_wraps)]
pub(super) const fn require_lasting(_name: &str, _folder: &Path) -> Result<()> {
    Ok(())
}

/// The name of a file system in memory or of a layer over another one, by its number in
/// `linux/magic.h`.
#[cfg(any(target_os = "linux", test))]
pub(super) const fn volatile(kind: u64) -> Option<&'static str> {
    match kind {
        0x0102_1994 => Some("tmpfs"),
        0x8584_58f6 => Some("ramfs"),
        0x794c_7630 => Some("overlay"),
        _ => None,
    }
}

fn lock(root: &Path) -> Result<fs::File> {
    let path = root.join(LOCK_FILE);
    if path.symlink_metadata().is_ok_and(|found| !found.is_file()) {
        return Err("the lock file of STORE is not a regular file".into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options
        .open(&path)
        .map_err(|error| format!("cannot open the lock file of STORE: {error}"))?;
    if !same_file(&file.metadata()?, &path.symlink_metadata()?) {
        return Err("the lock file of STORE changed while it was opened".into());
    }
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => {
            Err("a node or another step still uses STORE. Stop it first".into())
        }
        Err(fs::TryLockError::Error(error)) => Err(format!("cannot lock STORE: {error}").into()),
    }
}

#[cfg(unix)]
fn same_file(open: &fs::Metadata, named: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    named.is_file() && open.nlink() == 1 && (open.dev(), open.ino()) == (named.dev(), named.ino())
}

// The seats run Linux. Other systems only build this program.
#[cfg(not(unix))]
fn same_file(_open: &fs::Metadata, named: &fs::Metadata) -> bool {
    named.is_file()
}

/// Copy regular files and folders. A link, a socket or a device is refused.
fn tree(from: &Path, to: &Path, top: bool) -> std::io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        if top && entry.file_name() == LOCK_FILE {
            continue;
        }
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            fs::create_dir(&target)?;
            tree(&entry.path(), &target, false)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
            continue;
        } else {
            return Err(std::io::Error::new(
                ErrorKind::InvalidData,
                "an entry of the store is neither a file nor a folder",
            ));
        }
        // The readers of a store require the permissions that the node gave its folders.
        fs::set_permissions(&target, entry.metadata()?.permissions())?;
    }
    Ok(())
}
