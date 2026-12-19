// Derived content lookup. Canonical persisted manifests remain the sole source of truth.
type ManifestCid = [u8; sorafs_manifest::MAX_MANIFEST_ROOT_CID_BYTES];

/// Ascending site selection rank. The manifest ID is the lowercase hex digest.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ManifestCidCandidate {
    cid: ManifestCid,
    has_root_index: bool,
    file_count: usize,
    manifest_digest: [u8; 32],
}

impl ManifestCidCandidate {
    fn from_manifest(manifest: &StoredManifest) -> Result<Self, StorageError> {
        Ok(Self {
            cid: manifest.manifest_cid().try_into().map_err(|_| {
                corrupt_storage_state(manifest.manifest_path(), "invalid manifest CID length")
            })?,
            has_root_index: manifest
                .files()
                .iter()
                .any(|file| file.path.len() == 1 && file.path[0] == "index.html"),
            file_count: manifest.files().len(),
            manifest_digest: *manifest.manifest_digest(),
        })
    }
}

/// Two orderings over fixed-width keys. Site reads select the highest rank while generic CID
/// references select the lowest digest. Both remain logarithmic even for a single popular CID.
/// The writer reserves both insertions before crossing the durable publication boundary.
#[derive(Debug, Default)]
struct ManifestCidIndex {
    ranked: Vec<ManifestCidCandidate>,
    by_digest: Vec<(ManifestCid, [u8; 32])>,
    #[cfg(test)]
    lookup_comparisons: AtomicU64,
}

struct CidPositions {
    ranked: usize,
    by_digest: usize,
}

struct PreparedCidInsertion {
    positions: CidPositions,
    candidate: ManifestCidCandidate,
}

impl ManifestCidIndex {
    fn rebuild(manifests: &BTreeMap<String, Arc<StoredManifest>>) -> Result<Self, StorageError> {
        let mut index = Self::default();
        index.reserve(manifests.len())?;
        for manifest in manifests.values() {
            let candidate = ManifestCidCandidate::from_manifest(manifest)?;
            index.ranked.push(candidate);
            index
                .by_digest
                .push((candidate.cid, candidate.manifest_digest));
        }
        index.ranked.sort_unstable();
        index.by_digest.sort_unstable();
        Ok(index)
    }

    fn reserve(&mut self, additional: usize) -> Result<(), StorageError> {
        self.ranked
            .try_reserve(additional)
            .and_then(|()| self.by_digest.try_reserve(additional))
            .map_err(|_| {
                StorageError::ChunkStore(ChunkStoreError::AllocationFailed {
                    context: "derived CID lookup index",
                    requested: additional,
                })
            })
    }

    fn prepare_insert(
        &mut self,
        manifest: &StoredManifest,
    ) -> Result<PreparedCidInsertion, StorageError> {
        let candidate = ManifestCidCandidate::from_manifest(manifest)?;
        let duplicate = || {
            corrupt_storage_state(
                manifest.manifest_path(),
                "duplicate derived CID lookup entry",
            )
        };
        let positions = CidPositions {
            ranked: self
                .ranked
                .binary_search(&candidate)
                .err()
                .ok_or_else(duplicate)?,
            by_digest: self
                .by_digest
                .binary_search(&(candidate.cid, candidate.manifest_digest))
                .err()
                .ok_or_else(duplicate)?,
        };
        self.reserve(1)?;
        Ok(PreparedCidInsertion {
            positions,
            candidate,
        })
    }

    fn insert_prepared(&mut self, insertion: PreparedCidInsertion) {
        let PreparedCidInsertion {
            positions,
            candidate,
        } = insertion;
        self.ranked.insert(positions.ranked, candidate);
        self.by_digest.insert(
            positions.by_digest,
            (candidate.cid, candidate.manifest_digest),
        );
    }

    fn removal_position(&self, manifest: &StoredManifest) -> Result<CidPositions, StorageError> {
        let candidate = ManifestCidCandidate::from_manifest(manifest)?;
        let missing =
            |_| corrupt_storage_state(manifest.manifest_path(), "missing derived CID lookup entry");
        Ok(CidPositions {
            ranked: self.ranked.binary_search(&candidate).map_err(missing)?,
            by_digest: self
                .by_digest
                .binary_search(&(candidate.cid, candidate.manifest_digest))
                .map_err(missing)?,
        })
    }

    fn remove(&mut self, positions: CidPositions) {
        self.ranked.remove(positions.ranked);
        self.by_digest.remove(positions.by_digest);
    }

    fn preferred_digest(&self, cid: &[u8]) -> Option<&[u8; 32]> {
        #[cfg(test)]
        self.lookup_comparisons.store(0, Ordering::Relaxed);
        let upper = self.ranked.partition_point(|candidate| {
            #[cfg(test)]
            self.lookup_comparisons.fetch_add(1, Ordering::Relaxed);
            candidate.cid.as_slice() <= cid
        });
        let candidate = self.ranked.get(upper.checked_sub(1)?)?;
        (candidate.cid == cid).then_some(&candidate.manifest_digest)
    }

    fn lowest_digest(&self, cid: &ManifestCid) -> Option<&[u8; 32]> {
        let lower = self
            .by_digest
            .partition_point(|(candidate, _)| candidate < cid);
        let (candidate, digest) = self.by_digest.get(lower)?;
        (candidate == cid).then_some(digest)
    }
}
