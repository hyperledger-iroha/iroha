//! Bounded source rechecks for readers that need only an installed portable cut.
//!
//! The startup verifier still authenticates every parent, quorum, original row
//! and successor. Only after that succeeds can this process share its immutable
//! proof. Each borrower streams the exact original inputs again and compares them
//! with the seal made during that verification. Observers of interior history
//! still need the full verifier. A staged recovery has no authority to lend.

use super::*;
use iroha_allocation::AllocationBudget;

#[derive(Clone, Debug)]
pub(in crate::kura) struct InstalledPrefix {
    proof: VerifiedPortableCheckpointV1,
    seal: Option<Seal>,
}

#[derive(Clone, Copy, Debug)]
struct Seal {
    manifest: Hash,
    largest_field: u64,
    journal: Hash,
    genesis_len: u64,
    genesis_wire: Hash,
    frames: Hash,
}

impl std::ops::Deref for InstalledPrefix {
    type Target = VerifiedPortableCheckpointV1;
    fn deref(&self) -> &Self::Target {
        &self.proof
    }
}

impl InstalledPrefix {
    pub(super) fn recovering(proof: VerifiedPortableCheckpointV1) -> Self {
        Self { proof, seal: None }
    }

    pub(super) fn verified(
        proof: VerifiedPortableCheckpointV1,
        manifest: &Manifest,
        manifest_digest: Hash,
        largest_field: u64,
        hashes: &[HashOf<BlockHeader>],
    ) -> std::io::Result<Self> {
        // This is the exact H-element selection the verifier just checked.
        // The manifest's hashes field also includes H+1 and is untrusted here.
        let journal = Hash::new_from_writer(|out| {
            for hash in hashes {
                out.write_all(hash.as_ref())?;
            }
            Ok(())
        })?;
        Ok(Self {
            proof,
            seal: Some(Seal {
                manifest: manifest_digest,
                largest_field,
                journal,
                genesis_len: manifest.genesis_len,
                genesis_wire: manifest.genesis_wire,
                frames: manifest.frames,
            }),
        })
    }
}

/// One reusable, caller-funded I/O window. Keep the reservation and original
/// backing through allocator refusal, interrupted reads and later source checks.
pub(crate) struct ProofWindow(NativeFrameDestination);

impl ProofWindow {
    pub(crate) fn new(pool: &AllocationBudget) -> Self {
        Self(NativeFrameDestination::new(pool))
    }

    pub(crate) fn belongs_to(&self, pool: &AllocationBudget) -> bool {
        self.0.budget.same_pool(pool)
    }

    #[cfg(test)]
    pub(crate) fn backing(&self) -> Option<&[u8]> {
        self.0.bytes.as_ref().map(|bytes| bytes.as_slice())
    }

    #[inline(never)]
    pub(crate) fn recheck(
        &mut self,
        kura: &Kura,
        chain: &ChainId,
        network: NetworkId,
        count: usize,
        hash_at: &dyn Fn(usize) -> Option<HashOf<BlockHeader>>,
    ) -> proof::Attempt<VerifiedPortableCheckpointV1> {
        // Admission, including any exact backing failure, precedes the locks.
        let window = self
            .0
            .prepare(journal_scan::BATCH_BYTES, 1)
            .map_err(proof::storage_error)?
            .as_mut();
        let (mut prune_releases, mut canonical_releases) = (
            kura.prune_lock.defer_notifications(),
            kura.canonical_chain_lock.defer_notifications(),
        );
        let _prune = prune_releases.lock();
        kura.ensure_prune_recovery_not_required()
            .map_err(proof::storage_error)?;
        let _canonical = canonical_releases.lock();
        kura.ensure_canonical_storage_not_poisoned()
            .map_err(proof::storage_error)?;
        let mut store = kura.block_store.lock();
        let directory = kura.store_root.join(DIRECTORY);
        let Some(InstalledPrefix {
            proof,
            seal: Some(seal),
        }) = store.checkpoint_prefix.clone()
        else {
            return fail(
                &directory,
                "no fully verified portable checkpoint is installed",
            );
        };
        let height = proof.checkpoint().header().height().get();
        let extent = usize::try_from(height).map_err(|error| proof::storage_error(error.into()))?;
        let expected_chain = chain.as_str();
        if count < extent || proof.chain_id() != expected_chain || proof.network_id() != network {
            return fail(
                &directory,
                "portable checkpoint differs from the pinned source",
            );
        }
        // The two canonical decoder roots (manifest and proof frames) still
        // obey every enclosing field ceiling. Only authenticated extents can
        // generate a limit refusal, never an untrusted replacement header.
        norito::core::classify_decode_attempt(|| {
            norito::core::check_decode_field_length(seal.largest_field)
        })
        .map_err(|error| proof::storage_error(Error::CodecAttempt(error)))?;
        let manifest = original_file(&directory.join(MANIFEST)).map_err(proof::storage_error)?;
        if manifest
            .check_digest(MAX_MANIFEST, None, window)
            .map_err(proof::storage_error)?
            != seal.manifest
        {
            return fail(&directory, "installed portable checkpoint manifest changed");
        }
        let mut scratch = None;
        let reader = if kura.emergency_fast_startup_enabled() {
            &mut *store
        } else {
            store
                .checkpoint_reader(&mut scratch)
                .map_err(proof::storage_error)?
        };
        let journals = [
            reader
                .checkpoint_source(DATA_FILE_NAME)
                .map_err(proof::storage_error)?,
            reader
                .checkpoint_source(INDEX_FILE_NAME)
                .map_err(proof::storage_error)?,
            reader
                .checkpoint_source(HASHES_FILE_NAME)
                .map_err(proof::storage_error)?,
            reader
                .checkpoint_source(COUNT_FILE_NAME)
                .map_err(proof::storage_error)?,
        ];
        let [data, _, hashes, _] = &journals;
        if !hashes
            .matches_verified_journal(extent, hash_at, seal.journal, window)
            .map_err(proof::storage_error)?
        {
            return fail(&directory, "portable checkpoint observer journal changed");
        }
        let slot = reader.read_block_index(0).map_err(proof::storage_error)?;
        if slot.start != 0 || slot.length != seal.genesis_len {
            return fail(&directory, "portable checkpoint genesis source changed");
        }
        let genesis =
            stream_digest(data, seal.genesis_len, None, window).map_err(proof::storage_error)?;
        if genesis != seal.genesis_wire {
            return fail(&directory, "portable checkpoint genesis wire changed");
        }
        let mut digest = Hash::new(FILES_DOMAIN);
        for h in 2..=proof.successor_header().height {
            let file =
                original_file(&directory.join(frame_name(h))).map_err(proof::storage_error)?;
            digest = file
                .check_digest(MAX_PORTABLE_PREFIX_FRAME_BYTES, Some((digest, h)), window)
                .map_err(proof::storage_error)?;
        }
        if digest != seal.frames {
            return fail(&directory, "portable prefix original proof files changed");
        }
        for source in journals.iter().chain(std::iter::once(&manifest)) {
            source
                .revalidate()
                .map_err(|error| proof::storage_error(io(source.path(), error)))?;
        }
        Ok(proof)
    }
}

fn original_file(path: &Path) -> Result<Source> {
    Source::capture(path).map_err(|error| io(path, error))
}

impl Source {
    fn check_digest(
        &self,
        maximum: usize,
        parent: Option<(Hash, u64)>,
        window: &mut [u8],
    ) -> Result<Hash> {
        self.revalidate().map_err(|error| io(self.path(), error))?;
        let (_, _, length, ..) = self.snapshot.local_parts();
        if length == 0 || length > maximum as u64 {
            return Err(invalid(self.path(), "checkpoint source exceeds its bound"));
        }
        let digest = stream_digest(self, length, parent, window)?;
        self.finish_read(length)?;
        Ok(digest)
    }

    fn matches_verified_journal(
        &self,
        count: usize,
        hash_at: &dyn Fn(usize) -> Option<HashOf<BlockHeader>>,
        expected: Hash,
        window: &mut [u8],
    ) -> Result<bool> {
        const {
            assert!(
                journal_scan::BATCH_BYTES > 0
                    && journal_scan::BATCH_BYTES.is_multiple_of(Hash::LENGTH)
            )
        };
        let (_, _, file_len, ..) = self.snapshot.local_parts();
        let (_, bytes) = checked_block_hash_read_range(0, count, file_len)?;
        let mut index = 0;
        let mut matches = true;
        let actual = Hash::new_from_writer(|out| {
            stream(self, bytes, window, |chunk| {
                for raw in chunk.as_chunks::<{ Hash::LENGTH }>().0 {
                    // Check all canonical markers even after a mismatch.
                    let hash = journal_scan::decode_hash(*raw)?;
                    matches &= hash_at(index) == Some(hash);
                    index += 1;
                }
                out.write_all(chunk)
            })
        })
        .map_err(|error| io(self.path(), error))?;
        Ok(matches && index == count && actual == expected)
    }
}

fn stream_digest(
    source: &Source,
    length: u64,
    parent: Option<(Hash, u64)>,
    window: &mut [u8],
) -> Result<Hash> {
    // Preserve the original cumulative logical read charge independently
    // of the smaller physical destination reused for all the source bytes.
    let bytes = usize::try_from(length)?;
    norito::core::classify_decode_attempt(|| norito::core::reserve_decode_allocation(bytes))
        .map_err(Error::CodecAttempt)?;
    Hash::new_from_writer(|out| {
        if let Some((previous, height)) = parent {
            out.write_all(FILES_DOMAIN)?;
            out.write_all(previous.as_ref())?;
            out.write_all(&height.to_le_bytes())?;
        }
        stream(source, length, window, |chunk| out.write_all(chunk))
    })
    .map_err(|error| io(source.path(), error))
}

fn stream(
    source: &Source,
    length: u64,
    window: &mut [u8],
    mut consume: impl FnMut(&[u8]) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut offset = 0;
    while offset < length {
        let n = (length - offset).min(window.len() as u64) as usize;
        let chunk = &mut window[..n];
        iroha_fs::read_exact_at(source.file.file(), chunk, offset)?;
        consume(chunk)?;
        offset += n as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_bootstrap_recheck_streams_multiple_windows_and_binds_the_verified_journal() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source");
        let count = 2 * journal_scan::BATCH_BYTES / Hash::LENGTH + 1;
        let hashes: Vec<HashOf<BlockHeader>> = (0..count)
            .map(|index| HashOf::from_untyped_unchecked(Hash::new(index.to_le_bytes())))
            .collect();
        let bytes: Vec<_> = hashes.iter().flat_map(|hash| *hash.as_ref()).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = original_file(&path).unwrap();
        let mut window = [0; journal_scan::BATCH_BYTES];
        let previous = Hash::new(FILES_DOMAIN);
        let actual = file
            .check_digest(bytes.len(), Some((previous, 2)), &mut window)
            .unwrap();
        assert_eq!(actual, digest(previous, 2, &bytes));
        assert!(
            file.check_digest(bytes.len() - 1, None, &mut window)
                .is_err()
        );
        let pinned = |index: usize| hashes.get(index).copied();
        assert!(
            file.matches_verified_journal(count, &pinned, Hash::new(&bytes), &mut window)
                .unwrap()
        );
        // Even matching pinned and durable sources cannot replace the prefix
        // whose parent contexts the startup verifier actually certified.
        assert!(
            !file
                .matches_verified_journal(count, &pinned, Hash::new(b"unrelated"), &mut window)
                .unwrap()
        );
    }
}
