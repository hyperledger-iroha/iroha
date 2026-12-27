// Assignment-bound publisher bytes are isolated from the admitted manifest index. Only the native
// provider ingest worker may consume them, after obtaining its independent finalized authorization.

use sorafs_car::publisher::{
    PUBLISHER_SOURCE_HEADER_MAX_BYTES_V1, PublisherSourceChunkRequestV1, PublisherSourceHeaderV1,
};
const PUBLISHER_SOURCE_DIR_V1: &str = ".publisher-sources";
const PUBLISHER_SOURCE_PREPARATION_V1: &str = ".complete-preparation";
const PUBLISHER_SOURCE_METADATA_V1: &str = "source.to";
const PUBLISHER_SOURCE_CACHE_BYTES_V1: u64 = 16 * 1024 * 1024;
const PUBLISHER_SOURCE_CACHE_ENTRIES_V1: usize = 32;

#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_node::store::StoredPublisherSourceV1")]
struct StoredPublisherSourceV1 {
    version: u8,
    deadline_epoch: u64,
    header: PublisherSourceHeaderV1,
}

fn publisher_source_rejected() -> StorageError {
    StorageError::Io(io::Error::new(
        io::ErrorKind::InvalidData,
        "publisher source rejected",
    ))
}

/// Whether a staged header itself is unusable, as opposed to this read of it failing.
fn publisher_session_damaged(error: &StorageError) -> bool {
    // Inside a caller's decode scope, its spent budget can refuse a healthy header. Only a
    // read outside such a scope tells the two apart.
    !norito::core::decode_limits_active()
        && !matches!(error, StorageError::Io(error) if transient_read_error(error))
}

/// The staged file of one planned chunk.
fn staged_chunk(session: &Path, index: usize, chunk: &sorafs_car::CarChunk) -> ChunkFileRecord {
    ChunkFileRecord {
        path: session.join(format!("chunk-{index:08x}")),
        offset: chunk.offset,
        length: chunk.length,
        digest: chunk.digest,
        role: None,
        group_id: None,
    }
}

/// Remove one session's unadmitted bytes. An unremovable directory is left for the operator:
/// only its own assignment stays blocked.
fn discard_publisher_session(cache: &mut PublisherSourceCacheV1, path: &Path, order: [u8; 32]) {
    cache.remove(&order);
    if let Err(error) = remove_transaction_directory(path) {
        iroha_logger::warn!(
            %error,
            path = %path.display(),
            "cannot remove a publisher staging session"
        );
    }
}

#[derive(Debug)]
struct VerifiedPublisherSourceV1 {
    source: StoredPublisherSourceV1,
    manifest: ManifestV1,
    plan: CarBuildPlan,
    header_digest: [u8; 32],
    manifest_digest: [u8; 32],
    identity: iroha_fs::FileSnapshot,
    encoded_bytes: u64,
}

#[derive(Debug, Default)]
struct PublisherSourceCacheV1 {
    entries: BTreeMap<[u8; 32], (u64, Arc<VerifiedPublisherSourceV1>)>,
    encoded_bytes: u64,
    clock: u64,
    /// Complete sessions that an ingest reads without holding the staging lock. Until it
    /// ends, nothing else may remove or replace their files.
    ingesting: BTreeMap<[u8; 32], Arc<VerifiedPublisherSourceV1>>,
    #[cfg(test)]
    loads: usize,
}

/// Marks one session as read by an ingest until dropped.
struct PublisherSourceUseV1<'a> {
    sources: &'a Mutex<PublisherSourceCacheV1>,
    order: [u8; 32],
}
impl Drop for PublisherSourceUseV1<'_> {
    fn drop(&mut self) {
        self.sources
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ingesting
            .remove(&self.order);
    }
}

impl PublisherSourceCacheV1 {
    fn remove(&mut self, order: &[u8; 32]) {
        if let Some((_, entry)) = self.entries.remove(order) {
            self.encoded_bytes = self.encoded_bytes.saturating_sub(entry.encoded_bytes);
        }
    }
    fn retain(&mut self, source: Arc<VerifiedPublisherSourceV1>, config: &StorageConfig) {
        let limit = config
            .max_capacity_bytes()
            .0
            .min(PUBLISHER_SOURCE_CACHE_BYTES_V1);
        let entries = config.max_pins().min(PUBLISHER_SOURCE_CACHE_ENTRIES_V1);
        self.remove(&source.source.header.order_id);
        if source.encoded_bytes > limit || entries == 0 {
            return;
        }
        while self.entries.len() >= entries || self.encoded_bytes + source.encoded_bytes > limit {
            let Some(order) = self
                .entries
                .iter()
                .min_by_key(|(_, (age, _))| *age)
                .map(|(order, _)| *order)
            else {
                break;
            };
            self.remove(&order);
        }
        self.clock = self.clock.saturating_add(1);
        self.encoded_bytes += source.encoded_bytes;
        self.entries
            .insert(source.source.header.order_id, (self.clock, source));
    }
    fn load(
        &mut self,
        path: &Path,
        order: [u8; 32],
        config: &StorageConfig,
    ) -> Result<Arc<VerifiedPublisherSourceV1>, StorageError> {
        if let Some((_, entry)) = self.entries.get(&order) {
            if let Err(error) = entry.check_identity(path) {
                self.remove(&order);
                return Err(error);
            }
            let result = Arc::clone(entry);
            self.clock = self.clock.saturating_add(1);
            if let Some((age, _)) = self.entries.get_mut(&order) {
                *age = self.clock;
            }
            return Ok(result);
        }
        let entry = Arc::new(read_publisher_source(path)?);
        if entry.source.header.order_id != order {
            return Err(publisher_source_rejected());
        }
        #[cfg(test)]
        {
            self.loads += 1;
        }
        self.retain(Arc::clone(&entry), config);
        Ok(entry)
    }
}
impl VerifiedPublisherSourceV1 {
    fn check_identity(&self, path: &Path) -> Result<(), StorageError> {
        validate_real_directory(path.parent().ok_or_else(publisher_source_rejected)?)?;
        validate_real_directory(path)?;
        let file = path.join(PUBLISHER_SOURCE_METADATA_V1);
        let original = RetainedFile::open_regular(&file)?;
        let current = FileMetadata::of(original.file())?;
        validate_bounded_file_metadata(
            &file,
            &current,
            (PUBLISHER_SOURCE_HEADER_MAX_BYTES_V1 + 1024) as u64,
        )?;
        if self.identity != original.snapshot()? {
            return Err(publisher_source_rejected());
        }
        Ok(())
    }
}
fn read_publisher_source(path: &Path) -> Result<VerifiedPublisherSourceV1, StorageError> {
    validate_real_directory(path.parent().ok_or_else(publisher_source_rejected)?)?;
    validate_real_directory(path)?;
    let metadata_path = path.join(PUBLISHER_SOURCE_METADATA_V1);
    let original = RetainedFile::open_regular(&metadata_path)?;
    let before = original.snapshot()?;
    let bytes = read_bounded_regular_file(
        &path.join(PUBLISHER_SOURCE_METADATA_V1),
        (PUBLISHER_SOURCE_HEADER_MAX_BYTES_V1 + 1024) as u64,
    )?;
    let metadata: StoredPublisherSourceV1 = norito::decode_canonical_with_limits(
        &bytes,
        storage_decode_limits((PUBLISHER_SOURCE_HEADER_MAX_BYTES_V1 + 1024) as u64),
    )?;
    if metadata.version != 1 || metadata.deadline_epoch == 0 {
        return Err(publisher_source_rejected());
    }
    let (manifest, plan) = metadata
        .header
        .verify()
        .map_err(|_| publisher_source_rejected())?;
    let header_digest = metadata
        .header
        .canonical_digest()
        .map_err(|_| publisher_source_rejected())?;
    let manifest_digest = *manifest.digest()?.as_bytes();
    let identity = original.snapshot()?;
    if before != identity {
        return Err(unstable_artifact(&metadata_path));
    }
    Ok(VerifiedPublisherSourceV1 {
        source: metadata,
        manifest,
        plan,
        header_digest,
        manifest_digest,
        identity,
        encoded_bytes: bytes.len() as u64,
    })
}

/// Local byte availability for one exact, currently authorized publisher assignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublisherSourceProgressV1 {
    /// No matching staging session exists for this assignment.
    NeedsHeader,
    /// The header and preceding chunks verified. This ordinal is missing.
    NeedsChunk(usize),
    /// The source is fully staged or its identical payload has already been admitted locally.
    Available,
}

impl StorageBackend {
    /// Locate the first missing part of the current authenticated assignment.
    /// This read does not admit bytes or assert native provider completion. The caller
    /// supplies the exact current assignment and its certified staging deadline.
    pub fn publisher_source_progress(
        &self,
        provider: [u8; 32],
        order: [u8; 32],
        manifest: [u8; 32],
        revision: u64,
        deadline_epoch: u64,
    ) -> Result<PublisherSourceProgressV1, StorageError> {
        self.ensure_durability_healthy()?;
        let now = crate::unix_now_secs();
        if self.config.provider_id().map(|id| *id.as_bytes()) != Some(provider)
            || revision == 0
            || now == 0
            || now > deadline_epoch
        {
            return Err(publisher_source_rejected());
        }
        let mut cache = self
            .publisher_sources
            .lock()
            .map_err(|_| publisher_source_rejected())?;
        // Native ingest publishes the verified payload before it retires its staging directory
        // under this lock. Other assignments may also already hold the identical payload.
        if self.with_manifest_io_by_digest(&manifest, StoredManifest::payload_available)?
            == Some(true)
        {
            return Ok(PublisherSourceProgressV1::Available);
        }
        let path = self
            .root_dir
            .join(PUBLISHER_SOURCE_DIR_V1)
            .join(hex::encode(order));
        match fs::symlink_metadata(&path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(PublisherSourceProgressV1::NeedsHeader);
            }
            result => {
                result?;
            }
        }
        let source = match cache.load(&path, order, &self.config) {
            // A crash can leave the new session directory before header publication. The
            // authenticated writer already recovers that state under the same staging lock.
            Err(StorageError::Io(err)) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(PublisherSourceProgressV1::NeedsHeader);
            }
            result => result?,
        };
        let header = &source.source.header;
        if header.provider_id != provider
            || source.manifest_digest != manifest
            || header.assignment_revision != revision
            || source.source.deadline_epoch != deadline_epoch
        {
            return Ok(PublisherSourceProgressV1::NeedsHeader);
        }
        // An ingest starts only from a complete session.
        if cache.ingesting.contains_key(&order) {
            return Ok(PublisherSourceProgressV1::Available);
        }
        for (index, chunk) in source.plan.chunks.iter().enumerate() {
            match read_verified_chunk(&staged_chunk(&path, index, chunk), index) {
                Ok(_) => {}
                // An upload atomically replaces a damaged chunk as well as an absent one.
                Err(error) if chunk_damaged(&error) => {
                    source.check_identity(&path)?;
                    return Ok(PublisherSourceProgressV1::NeedsChunk(index));
                }
                Err(error) => return Err(error.into()),
            }
        }
        source.check_identity(&path)?;
        Ok(PublisherSourceProgressV1::Available)
    }

    /// Reserve restart-safe staging for one publisher-authenticated finalized assignment.
    ///
    /// The trusted caller must authenticate the request's publisher, exact provider/order/revision,
    /// current approved pin and inclusive order deadline in one finalized State view. These values
    /// are informational bindings, not authority capabilities. Staging never serves or proves bytes.
    /// Total reserved staging bytes, including metadata, are bounded by `max_capacity_bytes`, with
    /// at most `max_pins` sessions, independently of the admitted-storage budget.
    /// Verified metadata is cached for at most 32 sessions and 16 MiB of canonical metadata, further
    /// limited by the configured session and capacity quotas. Decoded metadata is bounded by these
    /// limits and the per-header decode limits; the byte counter does not measure allocator RSS.
    pub fn stage_publisher_source(
        &self,
        header: &PublisherSourceHeaderV1,
        deadline_epoch: u64,
        finalized_epoch: u64,
    ) -> Result<[u8; 32], StorageError> {
        let wall_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| publisher_source_rejected())?
            .as_secs();
        let (manifest, plan) = header.verify().map_err(|_| publisher_source_rejected())?;
        let header_digest = header
            .canonical_digest()
            .map_err(|_| publisher_source_rejected())?;
        if finalized_epoch == 0
            || deadline_epoch < finalized_epoch
            || deadline_epoch < wall_epoch
            || deadline_epoch > manifest.pin_policy.retention_epoch
            || self.config.provider_id().map(|id| *id.as_bytes()) != Some(header.provider_id)
        {
            return Err(publisher_source_rejected());
        }
        let mut cache = self
            .publisher_sources
            .lock()
            .map_err(|_| publisher_source_rejected())?;
        let root = self.root_dir.join(PUBLISHER_SOURCE_DIR_V1);
        fs::create_dir_all(&root)?;
        validate_real_directory(&root)?;
        let target = root.join(hex::encode(header.order_id));
        let metadata = StoredPublisherSourceV1 {
            version: 1,
            deadline_epoch,
            header: header.clone(),
        };
        let encoded = norito::encode_canonical(&metadata)?;
        let required = manifest
            .content_length
            .checked_add(encoded.len() as u64)
            .ok_or_else(publisher_source_rejected)?;
        if let Some(digest) = self.reserve_publisher_source_space(
            &mut cache,
            &root,
            &metadata,
            required,
            finalized_epoch.max(wall_epoch),
        )? {
            return Ok(digest);
        }
        fs::create_dir(&target)?;
        sync_directory(&root)?;
        write_atomic(&target.join(PUBLISHER_SOURCE_METADATA_V1), &encoded)?;
        let identity =
            RetainedFile::open_regular(target.join(PUBLISHER_SOURCE_METADATA_V1))?.snapshot()?;
        cache.retain(
            Arc::new(VerifiedPublisherSourceV1 {
                manifest_digest: *manifest.digest()?.as_bytes(),
                source: metadata,
                manifest,
                plan,
                header_digest,
                identity,
                encoded_bytes: encoded.len() as u64,
            }),
            &self.config,
        );
        Ok(header_digest)
    }

    /// Load one staging session, or discard it when it expired or no longer verifies.
    ///
    /// Staged bytes are unadmitted, so losing a session only makes its publisher send it
    /// again. One damaged session or stray file must not stop every other publisher.
    fn live_publisher_session(
        &self,
        cache: &mut PublisherSourceCacheV1,
        path: &Path,
        through_epoch: u64,
    ) -> Result<Option<Arc<VerifiedPublisherSourceV1>>, StorageError> {
        let name = path.file_name().and_then(std::ffi::OsStr::to_str);
        if name == Some(PUBLISHER_SOURCE_PREPARATION_V1) {
            remove_transaction_directory(path)?;
            return Ok(None);
        }
        let mut order = [0; 32];
        if !name.is_some_and(|name| {
            is_canonical_manifest_id(name) && hex::decode_to_slice(name, &mut order).is_ok()
        }) {
            iroha_logger::warn!(path = %path.display(), "ignoring unknown publisher staging entry");
            return Ok(None);
        }
        if let Some(session) = cache.ingesting.get(&order) {
            // The ingest checks the files and the deadline itself, and removes the session
            // when it ends. Until then only its size matters here.
            return Ok(Some(Arc::clone(session)));
        }
        // The first load drops a cached copy whose file changed. The second reads the file.
        let session = cache
            .load(path, order, &self.config)
            .or_else(|_| cache.load(path, order, &self.config));
        let reason = match session {
            Ok(session) if session.source.deadline_epoch >= through_epoch => {
                return Ok(Some(session));
            }
            Ok(_) => None,
            Err(error) if publisher_session_damaged(&error) => Some(error),
            Err(error) => return Err(error),
        };
        if let Some(error) = reason {
            iroha_logger::warn!(
                %error,
                order_id = %hex::encode(order),
                "discarding a damaged publisher staging session"
            );
        }
        discard_publisher_session(cache, path, order);
        Ok(None)
    }

    /// Remove staging sessions whose assignment deadline passed. Returns without waiting
    /// while a publisher or the ingest worker uses the staging area.
    pub(crate) fn reclaim_expired_publisher_sources(
        &self,
        now_epoch: u64,
    ) -> Result<(), StorageError> {
        let Ok(mut cache) = self.publisher_sources.try_lock() else {
            return Ok(());
        };
        let entries = match fs::read_dir(self.root_dir.join(PUBLISHER_SOURCE_DIR_V1)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(StorageError::Io(error)),
        };
        for entry in entries {
            self.live_publisher_session(&mut cache, &entry?.path(), now_epoch)?;
        }
        Ok(())
    }

    fn reserve_publisher_source_space(
        &self,
        cache: &mut PublisherSourceCacheV1,
        root: &Path,
        metadata: &StoredPublisherSourceV1,
        required: u64,
        through_epoch: u64,
    ) -> Result<Option<[u8; 32]>, StorageError> {
        let mut reserved = 0_u64;
        let mut sessions = 0_usize;
        for entry in fs::read_dir(root)? {
            let path = entry?.path();
            let Some(existing) = self.live_publisher_session(cache, &path, through_epoch)? else {
                continue;
            };
            let order = existing.source.header.order_id;
            if order == metadata.header.order_id {
                if existing.source.header == metadata.header
                    && existing.source.deadline_epoch == metadata.deadline_epoch
                {
                    return Ok(Some(existing.header_digest));
                }
                if existing.source.header.assignment_revision >= metadata.header.assignment_revision
                    || cache.ingesting.contains_key(&order)
                {
                    return Err(publisher_source_rejected());
                }
                // The trusted caller rechecked the new finalized revision. Old bytes cannot cross
                // that boundary, even when the manifest happens to be identical.
                remove_transaction_directory(&path)?;
                cache.remove(&order);
                continue;
            }
            reserved = reserved
                .checked_add(existing.manifest.content_length)
                .and_then(|total| total.checked_add(existing.encoded_bytes))
                .ok_or_else(publisher_source_rejected)?;
            sessions += 1;
            if sessions >= self.config.max_pins() {
                return Err(StorageError::PinLimitReached {
                    limit: self.config.max_pins(),
                });
            }
        }
        // An empty inventory still needs a slot for this new source.
        if self.config.max_pins() == 0 {
            return Err(StorageError::PinLimitReached { limit: 0 });
        }
        let available = self.config.max_capacity_bytes().0.saturating_sub(reserved);
        if required > available {
            return Err(StorageError::CapacityExceeded {
                required,
                available,
            });
        }
        // The ingest writes a second copy before the staged one is removed. Refuse now what
        // it could not store.
        self.ensure_staging_space(required.saturating_mul(2))?;
        Ok(None)
    }

    /// Check that `bytes` more staging leaves the space that running ingests and control
    /// writes need. Every staged write repeats this, because other sessions share the disk.
    fn ensure_staging_space(&self, bytes: u64) -> Result<(), StorageError> {
        let ingesting = self
            .state
            .read()
            .expect("storage state poisoned")
            .reserved_bytes;
        ensure_free_space(self.free_disk_bytes()?, ingesting.saturating_add(bytes))
    }

    /// Publish a fresh, complete publisher source for one authenticated assignment.
    ///
    /// The caller supplies the retained verified CAR's payload stream and freshly authenticates
    /// the same provider, order, manifest, revision and deadline on each authority callback.
    /// The callback returns the current finalized epoch. The cheap deadline callback checks the
    /// original UTC and monotonic bounds during copying. Neither callback may reenter storage.
    /// An existing session returns `false` and remains available for ordinary resumable staging.
    /// The native worker independently authenticates the completed source before admitting it.
    pub fn stage_complete_publisher_source(
        &self,
        header: &PublisherSourceHeaderV1,
        deadline_epoch: u64,
        payload: &mut impl Read,
        mut current_authority: impl FnMut() -> Result<u64, StorageError>,
        mut check_deadline: impl FnMut() -> Result<(), StorageError>,
    ) -> Result<bool, StorageError> {
        self.ensure_durability_healthy()?;
        let (manifest, _) = header.verify().map_err(|_| publisher_source_rejected())?;
        if self.config.provider_id().map(|id| *id.as_bytes()) != Some(header.provider_id)
            || deadline_epoch > manifest.pin_policy.retention_epoch
        {
            return Err(publisher_source_rejected());
        }
        let mut cache = self
            .publisher_sources
            .lock()
            .map_err(|_| publisher_source_rejected())?;
        self.ensure_durability_healthy()?;
        let mut authorize = || {
            let epoch = current_authority()?;
            let wall = crate::unix_now_secs();
            if wall == 0 || epoch == 0 || epoch.max(wall) > deadline_epoch {
                return Err(publisher_source_rejected());
            }
            Ok(epoch.max(wall))
        };
        check_deadline()?;
        let through_epoch = authorize()?;
        check_deadline()?;
        let root = OwnerDirectory::open_or_create(self.root_dir.join(PUBLISHER_SOURCE_DIR_V1))?;
        let name = hex::encode(header.order_id);
        if root.open_child_optional(&name)?.is_some() {
            return Ok(false);
        }
        let metadata = StoredPublisherSourceV1 {
            version: 1,
            deadline_epoch,
            header: header.clone(),
        };
        let encoded = norito::encode_canonical(&metadata)?;
        let required = manifest
            .content_length
            .checked_add(encoded.len() as u64)
            .ok_or_else(publisher_source_rejected)?;
        if self
            .reserve_publisher_source_space(
                &mut cache,
                root.path(),
                &metadata,
                required,
                through_epoch,
            )?
            .is_some()
        {
            return Ok(false);
        }

        // Only one preparation can exist under the exclusive store and publisher locks.
        // A stopped writer leaves private scratch that the next reservation removes. Readers
        // consider only canonical order names, so a prefix can never become an ingest source.
        let mut preparation =
            StagingDirectory::new(root.create_child(PUBLISHER_SOURCE_PREPARATION_V1)?);
        let directory = preparation
            .original
            .as_ref()
            .ok_or_else(publisher_source_rejected)?;
        directory.write_private_atomic(
            PUBLISHER_SOURCE_METADATA_V1,
            &encoded,
            PublishMode::CreateNew,
        )?;
        let max_chunk = header
            .chunks
            .iter()
            .map(|chunk| chunk.length)
            .max()
            .unwrap_or(0);
        if max_chunk > sorafs_car::CHUNK_STORE_MAX_CHUNK_BYTES {
            return Err(publisher_source_rejected());
        }
        let mut bytes = Vec::new();
        norito::core::reserve_decode_allocation(max_chunk as usize)?;
        bytes
            .try_reserve_exact(max_chunk as usize)
            .map_err(|_| publisher_source_rejected())?;
        let mut digest = blake3::Hasher::new();
        for (index, chunk) in header.chunks.iter().enumerate() {
            check_deadline()?;
            bytes.resize(chunk.length as usize, 0);
            payload.read_exact(&mut bytes)?;
            if blake3::hash(&bytes).as_bytes() != &chunk.digest {
                return Err(publisher_source_rejected());
            }
            digest.update(&bytes);
            check_deadline()?;
            self.ensure_staging_space(u64::from(chunk.length))?;
            directory.write_private_atomic(
                format!("chunk-{index:08x}"),
                &bytes,
                PublishMode::CreateNew,
            )?;
        }
        if payload.read(&mut [0u8; 1])? != 0
            || digest.finalize().as_bytes() != &header.payload_digest
        {
            return Err(publisher_source_rejected());
        }
        check_deadline()?;
        authorize()?;
        check_deadline()?;
        let target = root.path().join(name);
        let published = match move_original_directory(preparation.take_original()?, &target) {
            Ok(published) => published,
            Err(error @ AtomicWriteError::DurabilityUncertain { .. }) => {
                self.fail_stop_durability(&error);
                return Err(error.into_storage_error());
            }
            Err(error) => return Err(error.into_storage_error()),
        };
        if let Err(refusal) = authorize().and_then(|_| check_deadline()) {
            // The ingest worker cannot enter this source while the publisher mutex is held.
            // Remove only the exact directory just published before allowing another lookup.
            if let Err(source) = published.remove() {
                let error = AtomicWriteError::DurabilityUncertain {
                    path: target,
                    source,
                };
                self.fail_stop_durability(&error);
                return Err(error.into_storage_error());
            }
            return Err(refusal);
        }
        Ok(true)
    }

    /// Persist one exact signed-request chunk for the currently authorized staging session.
    /// The trusted caller must repeat the same finalized publisher/assignment checks on every call.
    pub fn stage_publisher_source_chunk(
        &self,
        request: &PublisherSourceChunkRequestV1,
        finalized_epoch: u64,
    ) -> Result<(), StorageError> {
        let mut cache = self
            .publisher_sources
            .lock()
            .map_err(|_| publisher_source_rejected())?;
        let path = self
            .root_dir
            .join(PUBLISHER_SOURCE_DIR_V1)
            .join(hex::encode(request.order_id));
        let source = cache.load(&path, request.order_id, &self.config)?;
        let wall_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| publisher_source_rejected())?
            .as_secs();
        if source.source.header.provider_id != request.provider_id
            || self.config.provider_id().map(|id| *id.as_bytes()) != Some(request.provider_id)
            || source.source.header.assignment_revision != request.assignment_revision
            || source.manifest_digest != request.manifest_digest
            || source.source.deadline_epoch < finalized_epoch
            || source.source.deadline_epoch < wall_epoch
            || finalized_epoch == 0
            || source.header_digest != request.header_digest
        {
            return Err(publisher_source_rejected());
        }
        let chunk = source
            .source
            .header
            .chunks
            .get(request.upload.index as usize)
            .ok_or_else(publisher_source_rejected)?;
        let bytes = &request.upload.bytes;
        if bytes.len() != chunk.length as usize || blake3::hash(bytes).as_bytes() != &chunk.digest {
            return Err(publisher_source_rejected());
        }
        // An ingest starts only after every chunk arrived, so this one is a repetition.
        if cache.ingesting.contains_key(&request.order_id) {
            return Ok(());
        }
        self.ensure_staging_space(u64::from(chunk.length))?;
        write_atomic(
            &path.join(format!("chunk-{:08x}", request.upload.index)),
            bytes,
        )?;
        source.check_identity(&path)?;
        Ok(())
    }

    /// Consume complete staged bytes only after the native worker obtained current finality.
    /// Other publishers keep staging while this payload is verified and copied.
    /// A missing, incomplete or damaged session returns `None`, allowing ordinary governed source
    /// fetch. A damaged session is discarded.
    /// Full storage ingest revalidates every digest, PoR, canonical CAR and quota before admission.
    /// The caller must revalidate live authority in the callback, which runs for each buffered read
    /// and EOF, immediately before storage publication, and before returning success. Callback
    /// failures remain sticky. The callback must not reenter the storage backend.
    pub fn ingest_staged_publisher_source(
        &self,
        authorization: &crate::FinalizedProviderIngestAuthorizationV1,
        expected_assignment_revision: u64,
        current_authority: &mut impl FnMut() -> Result<(), StorageError>,
    ) -> Result<Option<String>, StorageError> {
        authorization
            .validate()
            .map_err(|_| publisher_source_rejected())?;
        current_authority()?;
        let mut cache = self
            .publisher_sources
            .lock()
            .map_err(|_| publisher_source_rejected())?;
        let path = self
            .root_dir
            .join(PUBLISHER_SOURCE_DIR_V1)
            .join(hex::encode(authorization.order_id()));
        if !path.try_exists()? {
            return Ok(None);
        }
        let wall_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| publisher_source_rejected())?
            .as_secs();
        let Some(source) = self.live_publisher_session(&mut cache, &path, wall_epoch)? else {
            return Ok(None);
        };
        let manifest = &source.manifest;
        let plan = &source.plan;
        if expected_assignment_revision == 0
            || source.source.header.assignment_revision != expected_assignment_revision
            || source.source.header.provider_id != authorization.provider_id()
            || self.config.provider_id().map(|id| *id.as_bytes())
                != Some(authorization.provider_id())
            || source.source.header.order_id != authorization.order_id()
            || source.manifest_digest != authorization.manifest_digest()
            || manifest.root_cid != authorization.manifest_cid()
            || manifest.content_length != authorization.content_length()
            || manifest.chunk_digest_sha3_256 != authorization.chunk_digest_sha3_256()
            || manifest.por_root != authorization.por_root()
            || canonical_profile_handle(manifest) != authorization.chunker_handle()
        {
            return Err(publisher_source_rejected());
        }
        for index in 0..plan.chunks.len() {
            if !path.join(format!("chunk-{index:08x}")).try_exists()? {
                return Ok(None);
            }
        }
        if cache.ingesting.contains_key(&authorization.order_id()) {
            return Err(publisher_source_rejected());
        }
        cache
            .ingesting
            .insert(authorization.order_id(), Arc::clone(&source));
        drop(cache);
        let session = PublisherSourceUseV1 {
            sources: &self.publisher_sources,
            order: authorization.order_id(),
        };
        let mut reader = PublisherSourceReaderV1 {
            path: &path,
            plan,
            index: 0,
            chunk: io::Cursor::new(Vec::new()),
            deadline: source.source.deadline_epoch,
            current_authority,
            failed: false,
            damaged: false,
        };
        let ingested = self.ingest_manifest_guarded(
            manifest,
            plan,
            &mut reader,
            (None, None),
            &mut |reader| {
                reader.check().map_err(StorageError::Io)?;
                source.check_identity(&path)
            },
        );
        if reader.damaged {
            iroha_logger::warn!(
                order_id = %hex::encode(authorization.order_id()),
                "discarding a publisher staging session with a damaged chunk"
            );
            let mut cache = self
                .publisher_sources
                .lock()
                .map_err(|_| publisher_source_rejected())?;
            discard_publisher_session(&mut cache, &path, authorization.order_id());
            drop(cache);
            drop(session);
            return Ok(None);
        }
        let manifest_id = ingested?;
        reader.check().map_err(StorageError::Io)?;
        source.check_identity(&path)?;
        {
            let mut cache = self
                .publisher_sources
                .lock()
                .map_err(|_| publisher_source_rejected())?;
            remove_transaction_directory(&path)?;
            cache.remove(&authorization.order_id());
        }
        drop(session);
        reader.check().map_err(StorageError::Io)?;
        Ok(Some(manifest_id))
    }
}

struct PublisherSourceReaderV1<'a, F: FnMut() -> Result<(), StorageError>> {
    path: &'a Path,
    plan: &'a CarBuildPlan,
    index: usize,
    chunk: io::Cursor<Vec<u8>>,
    deadline: u64,
    current_authority: &'a mut F,
    failed: bool,
    /// A staged chunk no longer matches the verified header.
    damaged: bool,
}
impl<F: FnMut() -> Result<(), StorageError>> PublisherSourceReaderV1<'_, F> {
    fn check(&mut self) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::other("publisher source authority unavailable"));
        }
        let result = (self.current_authority)().and_then(|()| {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| publisher_source_rejected())?
                .as_secs();
            if now > self.deadline {
                return Err(publisher_source_rejected());
            }
            Ok(())
        });
        if let Err(error) = result {
            self.failed = true;
            return Err(io::Error::other(error));
        }
        Ok(())
    }
}
impl<F: FnMut() -> Result<(), StorageError>> Read for PublisherSourceReaderV1<'_, F> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        if output.is_empty() {
            return Ok(0);
        }
        loop {
            let read = self.chunk.read(output)?;
            if read != 0 {
                return Ok(read);
            }
            let Some(chunk) = self.plan.chunks.get(self.index) else {
                return Ok(0);
            };
            // Release the exhausted allocation before reading the next bounded chunk.
            self.chunk = io::Cursor::new(Vec::new());
            let staged = staged_chunk(self.path, self.index, chunk);
            let bytes = read_verified_chunk(&staged, self.index).map_err(|error| {
                self.damaged = chunk_damaged(&error);
                match error {
                    ChunkStoreError::Io(error) => error,
                    error => io::Error::other(error),
                }
            })?;
            self.index += 1;
            self.chunk = io::Cursor::new(bytes);
            self.check()?;
        }
    }
}
