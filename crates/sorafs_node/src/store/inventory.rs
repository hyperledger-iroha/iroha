//! The durable list of stored manifests.
//!
//! The list is split into 256 files by the first byte of the manifest digest. Storing or
//! removing a manifest replaces one of them, so a change costs about 1/256 of a rewrite of the
//! whole list. That replacement is the commit point of the change.
//!
//! Startup deletes every payload that the list does not name, so the lost file of a payload
//! must never look like an empty one. Each file therefore exists, empty, before the first
//! payload that belongs to it moves into place, and startup refuses a payload whose file is
//! missing. A lost file without payloads only lowers the garbage collection totals.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

use iroha_fs::FileMetadata;
use norito::derive::{NoritoDeserialize, NoritoSerialize};
use sorafs_car::ChunkStoreError;
use sorafs_manifest::retention::RetentionSourceV1;

use super::{
    AtomicWriteError, StorageError, corrupt_storage_state, ensure_persistent_artifact_size,
    is_canonical_manifest_id, read_bounded_regular_file, storage_decode_limits, try_clone_bytes,
    try_clone_retention_source, try_clone_text, validate_manifest_id, write_atomic_classified,
};

pub(super) const INDEX_DIR_NAME: &str = "index";
pub(super) const INDEX_VERSION_V1: u8 = 1;
/// The largest file of the list.
const MAX_INDEX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// One file of the list: the manifests whose digests start with the same byte.
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_node::store::ManifestIndex")]
pub(super) struct ManifestIndex {
    pub(super) version: u8,
    /// Payload bytes that garbage collection freed from this part.
    pub(super) gc_freed_bytes_total: u64,
    /// Manifests that garbage collection removed from this part.
    pub(super) gc_evictions_total: u64,
    pub(super) entries: Vec<ManifestIndexEntry>,
}

impl Default for ManifestIndex {
    fn default() -> Self {
        Self {
            version: INDEX_VERSION_V1,
            gc_freed_bytes_total: 0,
            gc_evictions_total: 0,
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize)]
pub(super) struct ManifestIndexEntry {
    pub(super) manifest_id: String,
    pub(super) manifest_cid: Vec<u8>,
    pub(super) manifest_digest: [u8; 32],
    pub(super) payload_digest: [u8; 32],
    pub(super) content_length: u64,
    pub(super) chunk_profile_handle: String,
    pub(super) chunk_count: u32,
    pub(super) por_commitment_digest: [u8; 32],
    pub(super) pdp_commitment_digest: Option<[u8; 32]>,
    pub(super) stored_at_unix_secs: u64,
    #[norito(default)]
    pub(super) retention_epoch: u64,
    #[norito(default)]
    pub(super) retention_source: Option<RetentionSourceV1>,
    #[norito(default)]
    pub(super) last_access: u64,
}

impl ManifestIndexEntry {
    fn try_clone(&self) -> Result<Self, StorageError> {
        Ok(Self {
            manifest_id: try_clone_text(&self.manifest_id, "storage index manifest id")?,
            manifest_cid: try_clone_bytes(&self.manifest_cid, "storage index manifest CID")?,
            manifest_digest: self.manifest_digest,
            payload_digest: self.payload_digest,
            content_length: self.content_length,
            chunk_profile_handle: try_clone_text(
                &self.chunk_profile_handle,
                "storage index chunk profile",
            )?,
            chunk_count: self.chunk_count,
            por_commitment_digest: self.por_commitment_digest,
            pdp_commitment_digest: self.pdp_commitment_digest,
            stored_at_unix_secs: self.stored_at_unix_secs,
            retention_epoch: self.retention_epoch,
            retention_source: try_clone_retention_source(self.retention_source.as_ref())?,
            last_access: self.last_access,
        })
    }
}

impl ManifestIndex {
    fn read(path: &Path, number: u8) -> Result<Self, StorageError> {
        let bytes = read_bounded_regular_file(path, MAX_INDEX_FILE_BYTES)?;
        let index: Self = norito::decode_canonical_with_limits(
            &bytes,
            storage_decode_limits(MAX_INDEX_FILE_BYTES),
        )
        .map_err(|error| {
            corrupt_storage_state(path, format!("invalid canonical frame: {error}"))
        })?;
        if index.version != INDEX_VERSION_V1 {
            return Err(StorageError::UnsupportedIndexVersion {
                version: index.version,
            });
        }
        let mut known = BTreeSet::new();
        for entry in &index.entries {
            validate_manifest_id(&entry.manifest_id, &entry.manifest_digest, path)?;
            if entry.manifest_digest[0] != number {
                return Err(corrupt_storage_state(
                    path,
                    format!("manifest {} belongs to another file", entry.manifest_id),
                ));
            }
            if !known.insert(entry.manifest_digest) {
                return Err(corrupt_storage_state(
                    path,
                    format!("duplicate manifest id {}", entry.manifest_id),
                ));
            }
        }
        Ok(index)
    }

    fn try_clone(&self) -> Result<Self, StorageError> {
        let mut entries = Vec::new();
        // One more place, for the entry that a change may add.
        reserve(&mut entries, self.entries.len().saturating_add(1))?;
        for entry in &self.entries {
            entries.push(entry.try_clone()?);
        }
        Ok(Self {
            version: self.version,
            gc_freed_bytes_total: self.gc_freed_bytes_total,
            gc_evictions_total: self.gc_evictions_total,
            entries,
        })
    }

    fn encode(&self) -> Result<Vec<u8>, StorageError> {
        let bytes = norito::encode_canonical(self)?;
        ensure_persistent_artifact_size("storage index", &bytes, MAX_INDEX_FILE_BYTES)?;
        Ok(bytes)
    }
}

fn reserve(entries: &mut Vec<ManifestIndexEntry>, additional: usize) -> Result<(), StorageError> {
    entries.try_reserve_exact(additional).map_err(|_| {
        StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
            context: "storage index entries",
            requested: additional,
        })
    })
}

/// The file that a manifest ID, or a transaction name that starts with one, belongs to.
fn part_of(name: &str) -> Option<u8> {
    let manifest_id = name.get(..64)?;
    if !is_canonical_manifest_id(manifest_id) {
        return None;
    }
    u8::from_str_radix(&manifest_id[..2], 16).ok()
}

/// All stored manifests, as their files describe them.
#[derive(Debug)]
pub(super) struct Inventory {
    directory: PathBuf,
    /// The files that exist.
    parts: BTreeMap<u8, ManifestIndex>,
}

impl Inventory {
    /// Read and check every file in `directory`, for at most `max_entries` manifests.
    pub(super) fn open(directory: PathBuf, max_entries: usize) -> Result<Self, StorageError> {
        let mut inventory = Self {
            directory,
            parts: BTreeMap::new(),
        };
        let mut entries = 0_usize;
        for number in u8::MIN..=u8::MAX {
            let path = inventory.path(number);
            match FileMetadata::symlink_metadata(&path) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(StorageError::Io(error)),
            }
            let part = ManifestIndex::read(&path, number)?;
            entries = entries.saturating_add(part.entries.len());
            if entries > max_entries {
                return Err(StorageError::PinLimitReached { limit: max_entries });
            }
            inventory.parts.insert(number, part);
        }
        Ok(inventory)
    }

    /// Refuse to start if the file of a payload in one of `directories` is gone.
    ///
    /// Cleanup would take such a payload for an interrupted ingest and delete it. A name that
    /// the store does not use is left to that cleanup, which refuses it.
    pub(super) fn require_files_of_payloads(
        &self,
        directories: &[PathBuf],
    ) -> Result<(), StorageError> {
        for directory in directories {
            let payloads = match fs::read_dir(directory) {
                Ok(payloads) => payloads,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(StorageError::Io(error)),
            };
            for payload in payloads {
                let name = payload?.file_name();
                let Some(number) = name.to_str().and_then(part_of) else {
                    continue;
                };
                if !self.parts.contains_key(&number) {
                    return Err(corrupt_storage_state(
                        &self.path(number),
                        "the storage index file of a stored payload is missing; put back its last version, or move the data directory away and ingest again. An older version makes startup delete every payload stored since",
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn entries(&self) -> impl Iterator<Item = &ManifestIndexEntry> {
        self.parts.values().flat_map(|part| &part.entries)
    }

    pub(super) fn entries_mut(&mut self) -> impl Iterator<Item = &mut ManifestIndexEntry> {
        self.parts.values_mut().flat_map(|part| &mut part.entries)
    }

    /// Bytes and manifests that garbage collection removed since the store was created.
    pub(super) fn gc_totals(&self) -> (u64, u64) {
        self.parts
            .values()
            .fold((0, 0), |(bytes, evictions): (u64, u64), part| {
                (
                    bytes.saturating_add(part.gc_freed_bytes_total),
                    evictions.saturating_add(part.gc_evictions_total),
                )
            })
    }

    /// Start a change of the file that names `manifest_id`.
    ///
    /// The caller admits no other change until this one is installed or dropped.
    pub(super) fn change(&self, manifest_id: &str) -> Result<InventoryChange, StorageError> {
        let number = part_of(manifest_id).ok_or_else(|| {
            corrupt_storage_state(&self.directory, "manifest id must be canonical")
        })?;
        let current = self.parts.get(&number);
        Ok(InventoryChange {
            number,
            path: self.path(number),
            is_first: current.is_none(),
            part: match current {
                Some(part) => part.try_clone()?,
                None => ManifestIndex::default(),
            },
        })
    }

    /// Take over a change whose file was replaced.
    pub(super) fn install(&mut self, change: InventoryChange) {
        self.parts.insert(change.number, change.part);
    }

    fn path(&self, number: u8) -> PathBuf {
        self.directory.join(format!("{number:02x}.norito"))
    }
}

/// The next content of one file. It counts once [`Self::path`] holds [`Self::encode`].
#[derive(Debug)]
pub(super) struct InventoryChange {
    number: u8,
    path: PathBuf,
    is_first: bool,
    part: ManifestIndex,
}

impl InventoryChange {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn encode(&self) -> Result<Vec<u8>, StorageError> {
        self.part.encode()
    }

    /// Name one more manifest.
    pub(super) fn add(&mut self, entry: ManifestIndexEntry) -> Result<(), StorageError> {
        reserve(&mut self.part.entries, 1)?;
        self.part.entries.push(entry);
        Ok(())
    }

    /// Drop the one entry of `manifest_id` and count its bytes as freed.
    pub(super) fn remove(
        &mut self,
        manifest_id: &str,
        content_length: u64,
    ) -> Result<(), StorageError> {
        let before = self.part.entries.len();
        self.part
            .entries
            .retain(|entry| entry.manifest_id != manifest_id);
        if before.checked_sub(self.part.entries.len()) != Some(1) {
            return Err(corrupt_storage_state(
                &self.path,
                "manifest index must contain exactly one entry for eviction",
            ));
        }
        self.part.gc_freed_bytes_total = self
            .part
            .gc_freed_bytes_total
            .checked_add(content_length)
            .ok_or_else(|| corrupt_storage_state(&self.path, "GC freed-byte counter overflow"))?;
        self.part.gc_evictions_total = self
            .part
            .gc_evictions_total
            .checked_add(1)
            .ok_or_else(|| corrupt_storage_state(&self.path, "GC counter overflow"))?;
        Ok(())
    }

    /// Create the file, empty, if no manifest belonged to it yet.
    ///
    /// This must be durable before a payload of this file moves into place.
    pub(super) fn ensure_file(&self) -> Result<(), AtomicWriteError> {
        if !self.is_first {
            return Ok(());
        }
        let empty = ManifestIndex::default()
            .encode()
            .map_err(|error| AtomicWriteError::BeforeCommit(io::Error::other(error)))?;
        write_atomic_classified(&self.path, &empty)
    }
}
