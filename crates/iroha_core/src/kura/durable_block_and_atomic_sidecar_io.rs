// Durable block publication and atomic sidecar persistence primitives.
/// A synchronous proposal borrow and optional single-use result owner.
struct AppendProposal<'a> {
    /// The comparison covers the same immutable graph until storage finishes.
    compared: retained_result::Comparison<'a>,
    /// Consumed on the first whole encoding, even if quota or storage later refuses.
    result: Option<retained_result::AppendResult>,
    /// The body that the journal may already hold for this height.
    opening: Option<retained_result::Opening>,
    /// Only a complete canonical frame can cross the quota handoff.
    budgeted: Option<retained_result::StoredWire>,
}

impl AppendProposal<'_> {
    /// The funded frame can move only in the same codec and proposal scope.
    fn covers(&self, block: &SignedBlock) -> bool {
        self.compared.covers(block)
    }

    /// Finish an early body, or retire the image before calling the fallback
    /// writer or returning the whole frame. Only the append knows whether the
    /// journal still holds that body, so it retires the image of a finished one.
    /// No journal write, barrier or marker needs the scratch.
    fn encode(
        proposal: Option<&mut Self>,
        block: &SignedBlock,
    ) -> std::result::Result<retained_result::StoredWire, norito::Error> {
        let compared = if let Some(proposal) = proposal {
            if let Some(opening) = &proposal.opening
                && let Some(wire) = proposal
                    .result
                    .as_ref()
                    .and_then(|image| image.try_finish(block, proposal.compared, opening))
            {
                return Ok(wire);
            }
            if let Some(wire) = proposal
                .result
                .take()
                .and_then(|image| image.try_wire(block, proposal.compared))
            {
                #[cfg(test)]
                APPEND_RESULT_REUSES.set(APPEND_RESULT_REUSES.get() + 1);
                return Ok(wire);
            }
            proposal.compared.ordinary()
        } else {
            None
        };
        block
            .canonical_wire_with_proposal(compared)
            .map(retained_result::StoredWire::from_typed)
    }
}

/// Never retain a frame behind a busy writer, resident index or journal.
/// The proposal borrow survives and the ordinary encoder runs at the write.
fn acquire_for_append<G>(
    proposal: &mut Option<AppendProposal<'_>>,
    try_lock: impl FnOnce() -> Option<G>,
    lock: impl FnOnce() -> G,
) -> G {
    if let Some(proposal) = proposal
        && proposal.budgeted.is_some()
    {
        if let Some(guard) = try_lock() {
            return guard;
        }
        proposal.budgeted = None;
    }
    lock()
}

impl Kura {
    fn blocks_root_debug_file_bytes(root: &Path) -> Result<u64> {
        let path = root.join("blocks.jsonl");
        let metadata = match secure_file_metadata::from_path(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(Error::IO(error, path)),
        };
        if metadata.file_type().is_symlink()
            || !metadata.file_type().is_file()
            || !Self::sidecar_is_single_link(&metadata)
        {
            return Err(Error::IO(
                std::io::Error::new(
                    ErrorKind::InvalidData,
                    "debug block dump is not a single-link regular file",
                ),
                path,
            ));
        }
        Ok(metadata.len())
    }
    fn read_durable_hash_at_height(
        block_store: &mut BlockStore,
        height: u64,
    ) -> Result<Option<HashOf<BlockHeader>>> {
        let durable_count = block_store.read_durable_index_count()?;
        if durable_count < height {
            return Ok(None);
        }
        block_store
            .read_block_hash(height.saturating_sub(1))
            .map(Some)
    }
    /// Append a debug dump while the caller holds prune and canonical-chain
    /// locks. Pending canonical bytes are captured before the lower-order
    /// geometry/sidecar capacity locks.
    /// The caller retains both original notification owners until every outer
    /// prune/canonical and physical writer guard has retired.
    fn append_debug_block_dump(
        &self,
        block: &iroha_data_model::block::SharedSignedBlock,
        geometry_releases: &mut crate::publication_lock::DeferredPublicationFence<'_, ()>,
        sidecar_releases: &mut crate::publication_lock::DeferredPublicationFence<'_, ()>,
    ) {
        let path_guard = self.block_plain_text_path.lock();
        let Some(path) = path_guard.clone() else {
            return;
        };
        let mut bytes = Vec::new();
        if let Err(error) = norito::json::to_writer(&mut bytes, block.as_ref()) {
            warn!(?error, path = %path.display(), "Failed to encode debug block dump");
            return;
        }
        bytes.push(b'\n');
        let pending_canonical_bytes = match self
            .pending_canonical_capacity_bytes_under_prune_and_canonical_guards()
        {
            Ok(bytes) => bytes,
            Err(error) => {
                debug!(
                    ?error,
                    path = %path.display(),
                    "skipping debug block dump because pending canonical capacity is unavailable"
                );
                return;
            }
        };
        #[cfg(not(all(test, sumeragi_core_mutation = "HC357")))]
        let _geometry_guard = geometry_releases.lock();
        #[cfg(all(test, sumeragi_core_mutation = "HC357"))]
        let _geometry_guard = self.lane_geometry_lock.lock();
        #[cfg(not(all(test, sumeragi_core_mutation = "HC357")))]
        let _sidecar_guard = sidecar_releases.lock();
        #[cfg(all(test, sumeragi_core_mutation = "HC357"))]
        let _sidecar_guard = self.sidecar_lock.lock();
        if let Err(error) = self.validate_publication_disk_peak_locked(
            pending_canonical_bytes,
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            &path,
        ) {
            debug!(
                ?error,
                path = %path.display(),
                "skipping debug block dump to preserve reserved Kura capacity"
            );
            return;
        }
        let accounting_mutation = self
            .begin_total_disk_usage_mutation()
            .with_resource_paths(vec![path.clone()]);
        match self.append_bound_debug_block_dump(&path, &bytes) {
            Ok((before, after)) => {
                self.update_disk_usage_delta(before, after);
                accounting_mutation.finish();
            }
            Err(error) => warn!(
                ?error,
                path = %path.display(),
                "Failed to append debug block dump"
            ),
        }
    }
    fn append_bound_debug_block_dump(&self, path: &Path, bytes: &[u8]) -> Result<(u64, u64)> {
        let parent = path.parent().ok_or_else(|| {
            Error::IO(
                std::io::Error::new(ErrorKind::InvalidInput, "debug block dump has no parent"),
                path.to_path_buf(),
            )
        })?;
        let directory = Self::open_bound_progress_directory(&self.store_root, parent)?;
        let namespace = BoundProgressNamespace {
            data_path: path.to_path_buf(),
            index_path: path.to_path_buf(),
            directories: vec![directory],
        };
        let Some(expected) = Self::regular_sidecar_metadata_for(&self.store_root, path, parent)?
        else {
            #[cfg(windows)]
            let published = {
                // Every subsequent append admits a protected owner-only original.
                // A generic tempfile inherits the store DACL and cannot be admitted.
                self.durable_mutation_authorized()?;
                let owner = Self::native_evidence_parent(&namespace, path)?;
                let name = path.file_name().expect("native parent validated the leaf");
                match owner.write_private_atomic(name, bytes, iroha_fs::PublishMode::CreateNew) {
                    Ok(()) => true,
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
                    Err(error) => return Err(Error::IO(error, path.to_path_buf())),
                }
            };
            #[cfg(not(windows))]
            let published = Self::progress_mutation_namespace_unchanged(&namespace)
                && self.write_atomic_synced_noclobber(path, bytes)?;
            if !published {
                return Err(Error::IO(
                    std::io::Error::new(
                        ErrorKind::AlreadyExists,
                        "debug block dump appeared while proving no-clobber creation",
                    ),
                    path.to_path_buf(),
                ));
            }
            let created = Self::regular_sidecar_metadata_for(&self.store_root, path, parent)?
                .ok_or_else(|| {
                    Error::IO(
                        std::io::Error::new(
                            ErrorKind::InvalidData,
                            "debug block dump disappeared after no-clobber creation",
                        ),
                        path.to_path_buf(),
                    )
                })?;
            if created.file.len() != u64::try_from(bytes.len())?
                || !Self::progress_mutation_namespace_unchanged(&namespace)
            {
                return Err(Error::IO(
                    std::io::Error::new(
                        ErrorKind::InvalidData,
                        "debug block dump identity changed after no-clobber creation",
                    ),
                    path.to_path_buf(),
                ));
            }
            return Ok((0, created.file.len()));
        };
        let before = expected.file.len();
        let mut file = Self::open_bound_progress_file(&namespace, path, &expected)?;
        file.seek(SeekFrom::End(0))
            .and_then(|_| file.write_all(bytes))
            .map_err(|error| Error::IO(error, path.to_path_buf()))?;
        let after = secure_file_metadata::from_file(&file)
            .map_err(|error| Error::IO(error, path.to_path_buf()))?;
        let current = Self::regular_sidecar_metadata_for(&self.store_root, path, parent)?
            .ok_or_else(|| {
                Error::IO(
                    std::io::Error::new(
                        ErrorKind::InvalidData,
                        "debug block dump disappeared after bound append",
                    ),
                    path.to_path_buf(),
                )
            })?;
        if !Self::sidecar_metadata_same_object(&expected.file, &after)
            || !Self::sidecar_metadata_same_object(&after, &current.file)
            || !Self::sidecar_is_single_link(&after)
            || !Self::progress_mutation_namespace_unchanged(&namespace)
        {
            return Err(Error::IO(
                std::io::Error::new(
                    ErrorKind::InvalidData,
                    "debug block dump identity changed during bound append",
                ),
                path.to_path_buf(),
            ));
        }
        Ok((before, after.len()))
    }
    #[cfg(test)]
    fn persist_block_at_height(
        &self,
        block: &iroha_data_model::block::SharedSignedBlock,
        height: u64,
    ) -> Result<()> {
        let write_guard = self.lock_block_store_for_write();
        self.persist_block_at_height_while_locked(block, height, &write_guard, None)
            .map(drop)
    }
    /// Write `block` at `height`, make it durable, then lock the resident chain.
    ///
    /// The caller must not hold the resident-chain lock: readers of the resident chain
    /// keep running while the journals are written and synced. The returned guard is
    /// taken after the commit marker names the block and before the block-store lock is
    /// released, so the caller owns the resident chain before any reader can find the
    /// block in the durable store. No reader sees the store ahead of the resident chain.
    /// A failed write returns no guard.
    fn persist_block_at_height_while_locked(
        &self,
        block: &iroha_data_model::block::SharedSignedBlock,
        height: u64,
        _write_guard: &parking_lot::MutexGuard<'_, ()>,
        mut proposal: Option<AppendProposal<'_>>,
    ) -> Result<resident_inventory::ResidentGuard<'_, BlockData>> {
        self.ensure_canonical_storage_not_poisoned()?;
        #[cfg(test)]
        if self.fail_next_block_write.swap(false, Ordering::Relaxed) {
            return Err(Error::IO(
                std::io::Error::other("kura store_block injected failure"),
                PathBuf::from("block_store_test_fail"),
            ));
        }
        let start_height = height.saturating_sub(1);
        self.ensure_no_retired_rollback_intents()?;
        let mut block_store = acquire_for_append(
            &mut proposal,
            || self.block_store.try_lock(),
            || self.block_store.lock(),
        );
        #[cfg(test)]
        tests::unwind_after_append_journal_lock();
        let block_store_before = match Self::block_store_tracked_bytes(&mut block_store) {
            Ok(bytes) => Some(bytes),
            Err(err) => {
                warn!(?err, "failed to measure block store bytes before append");
                None
            }
        };
        let total_initialized = self.disk_usage_total_initialized.load(Ordering::Relaxed);
        let da_before = if total_initialized {
            match Self::da_payload_bytes_for_range(&block_store, start_height, 1) {
                Ok(bytes) => Some(bytes),
                Err(err) => {
                    warn!(?err, "failed to measure DA payload bytes before append");
                    None
                }
            }
        } else {
            None
        };
        let accounting_mutation = self.begin_canonical_physical_mutation(
            &mut block_store,
            CanonicalPhysicalOperation::Append {
                start_height,
                block_count: 1,
            },
        );
        let mut accounting_complete =
            block_store_before.is_some() && (!total_initialized || da_before.is_some());
        if let Err(error) = block_store.append_block_batch_at(
            start_height,
            std::slice::from_ref(block),
            self.max_disk_usage_bytes,
            proposal,
        ) {
            if matches!(error, Error::DaBlockRewriteCommitStateUnknown { .. }) {
                self.poison_canonical_storage("ambiguous DA block rewrite publication", &error);
            }
            return Err(error);
        }
        if let Some(message) = block_store.take_deferred_da_recovery_fault() {
            let recovery_error = Error::IO(
                std::io::Error::other(message),
                block_store.da_block_rewrite_stage_path(),
            );
            self.poison_canonical_storage("committed DA block rewrite recovery", &recovery_error);
            return Err(Error::CanonicalBlockCommittedRecoveryRequired {
                detail: format!(
                    "DA rewrite marker committed but body promotion could not complete: {recovery_error}"
                ),
            });
        }
        if let Err(error) = block_store.flush_pending_fsync(true) {
            let publication_is_ambiguous =
                matches!(error, Error::DaBlockRewriteCommitStateUnknown { .. });
            drop(block_store);
            if publication_is_ambiguous {
                self.poison_canonical_storage("ambiguous block append publication", &error);
            }
            return Err(error);
        }
        let rewritten_index = block_store.read_block_index(start_height)?;
        // The frame is durable, so the caller will keep this body in memory.
        if let Ok(index) = usize::try_from(start_height) {
            let charge = resident_body_charge(block, rewritten_index.length);
            self.resident_charges.lock().record(index, charge);
        }
        if !rewritten_index.is_evicted()
            && let Err(error) = block_store.remove_da_block_file(height)
        {
            warn!(
                ?error,
                height, "canonical inline rewrite is durable but stale DA-sidecar cleanup failed"
            );
            self.record_writer_fault("stale DA-sidecar cleanup", &error);
        }
        if let Some(block_store_before) = block_store_before {
            match Self::block_store_tracked_bytes(&mut block_store) {
                Ok(after_bytes) => self.update_disk_usage_delta(block_store_before, after_bytes),
                Err(err) => {
                    accounting_complete = false;
                    warn!(?err, "failed to measure block store bytes after append");
                }
            }
        }
        if let Some(da_before) = da_before {
            match Self::da_payload_bytes_for_range(&block_store, start_height, 1) {
                Ok(da_after) => self.update_total_disk_usage_delta(da_before, da_after),
                Err(err) => {
                    accounting_complete = false;
                    warn!(?err, "failed to measure DA payload bytes after append");
                }
            }
        }
        match usize::try_from(height) {
            Ok(persisted_count) => self.publish_durable_budget_snapshot(persisted_count, 0),
            Err(err) => {
                warn!(?err, height, "failed to cache Kura durable budget metadata");
                self.invalidate_durable_budget_snapshot();
            }
        }
        if accounting_complete {
            accounting_mutation.finish();
        }
        #[cfg(test)]
        if let Some(observe) = AFTER_DURABLE_APPEND.take() {
            observe();
        }
        // §13.4 HC1114 releases the block store before the resident chain is owned.
        #[cfg(all(test, sumeragi_core_mutation = "HC1114"))]
        drop(block_store);
        // Lock order here is block store, then resident chain. No other thread waits for
        // the block store while it holds the resident chain, so this cannot deadlock.
        let resident = self.block_data.lock();
        #[cfg(not(all(test, sumeragi_core_mutation = "HC1114")))]
        drop(block_store);
        Ok(resident)
    }
    fn store_block_durable(
        &self,
        block: &iroha_data_model::block::SharedSignedBlock,
        mut witness: Option<PreparedIndexWitness<'_>>,
    ) -> Result<()> {
        // Its helper lends the image and takes the writer lock, so wait before both.
        self.settle_early_body();
        // Freed after every lock and every deferred notification below, on each return.
        let mut evicted = Evicted::new(self);
        // The caller has already withdrawn the image and kept its payload pin.
        let result = witness
            .as_mut()
            .and_then(|checked| retained_result::AppendResult::from_witness(checked, block));
        // The complete publication owns notifications, including those emitted
        // by debug output while its physical writer and outer fences are retained.
        #[cfg(not(all(test, sumeragi_core_mutation = "HC357")))]
        let (mut prune_releases, mut canonical_releases) = (
            self.prune_lock.defer_notifications(),
            self.canonical_chain_lock.defer_notifications(),
        );
        let (mut geometry_releases, mut sidecar_releases) = (
            self.lane_geometry_lock.defer_notifications(),
            self.sidecar_lock.defer_notifications(),
        );
        #[cfg(not(all(test, sumeragi_core_mutation = "HC357")))]
        let _prune_guard = prune_releases.lock();
        #[cfg(all(test, sumeragi_core_mutation = "HC357"))]
        let _prune_guard = self.prune_lock.lock();
        self.ensure_prune_recovery_not_required()?;
        #[cfg(not(all(test, sumeragi_core_mutation = "HC357")))]
        let _canonical_chain_guard = canonical_releases.lock();
        #[cfg(all(test, sumeragi_core_mutation = "HC357"))]
        let _canonical_chain_guard = self.canonical_chain_lock.lock();
        self.resolve_canonical_storage_before_mutation()?;
        let block_hash = block.hash();
        let actual_height = block.header().height().get();
        let actual_height_usize = usize::try_from(actual_height)?;

        {
            let block_data = self.block_data.lock();
            self.ensure_prune_recovery_not_required()?;
            let complete_entries =
                block_data
                    .dense_entries()
                    .ok_or(Error::EmergencyFastAuxiliaryUnavailable {
                        subsystem: "canonical mutation",
                    })?;
            Self::validate_next_or_existing_block(
                complete_entries,
                actual_height,
                actual_height_usize,
                block_hash,
            )?;
            if actual_height <= u64::try_from(block_data.len())? {
                let chain_len = block_data.len();
                drop(block_data);
                drop(result);
                self.ensure_existing_block_wire_matches(block, actual_height, block_hash)?;
                self.check_publication_capacity_under_prune_and_canonical_guards()?;

                self.set_block_height_index_entry(actual_height_usize, block_hash);

                self.set_transaction_entrypoint_index_entry(
                    actual_height_usize,
                    block,
                    chain_len,
                    witness,
                );

                debug!(
                    height = actual_height,
                    ?block_hash,
                    "block already durably stored in Kura"
                );
                return Ok(());
            }
        }

        let opening = self.block_store.lock().early_opening(actual_height);
        // The quota encoder may hand its exact allocation to an uncontended
        // writer. Both sides check the live graph, registry and codec scope.
        let mut proposal = witness
            .as_ref()
            .and_then(|checked| retained_result::Comparison::from_witness(checked, block))
            .map(|compared| AppendProposal {
                compared,
                result,
                opening,
                budgeted: None,
            });
        self.check_storage_budget(block, proposal.as_mut())?;

        // Canonical mutation retains the original physical writer and block-data order.
        let write_guard = acquire_for_append(
            &mut proposal,
            || self.block_store_write_lock.try_lock(),
            || self.lock_block_store_for_write(),
        );
        let block_data = acquire_for_append(
            &mut proposal,
            || self.block_data.try_lock(),
            || self.block_data.lock(),
        );
        self.ensure_prune_recovery_not_required()?;
        let complete_entries =
            block_data
                .dense_entries()
                .ok_or(Error::EmergencyFastAuxiliaryUnavailable {
                    subsystem: "canonical mutation",
                })?;
        Self::validate_next_or_existing_block(
            complete_entries,
            actual_height,
            actual_height_usize,
            block_hash,
        )?;
        if actual_height <= u64::try_from(block_data.len())? {
            let chain_len = block_data.len();
            drop(block_data);
            drop(proposal);
            self.ensure_existing_block_wire_matches(block, actual_height, block_hash)?;

            // The canonical-chain guard still excludes another block mutation.
            // Release the physical writer before geometry/sidecar publication,
            // preserving the same lock order as the first exact-retry branch.
            drop(write_guard);
            self.set_block_height_index_entry(actual_height_usize, block_hash);

            self.set_transaction_entrypoint_index_entry(
                actual_height_usize,
                block,
                chain_len,
                witness,
            );

            debug!(
                height = actual_height,
                ?block_hash,
                "block was durably stored in Kura while waiting to append"
            );
            return Ok(());
        }
        let resident_len = block_data.len();
        // Resident-chain readers run during the journal writes and syncs. The prune,
        // canonical-chain and writer guards held here keep every other owner from
        // changing the chain length until the durable writer returns its guard.
        drop(block_data);
        let mut block_data = match self.persist_block_at_height_while_locked(
            block,
            actual_height,
            &write_guard,
            proposal,
        ) {
            Ok(block_data) => block_data,
            Err(err) => {
                if matches!(
                    err,
                    Error::DaBlockRewriteCommitStateUnknown { .. }
                        | Error::CanonicalBlockCommittedRecoveryRequired { .. }
                        | Error::CanonicalStoragePoisoned
                ) {
                    // Startup resolves the marker first, then applies or discards the durable
                    // association stage against the selected canonical block hash.
                    return Err(err);
                }
                // The pending-index remover acquires sidecar ownership. Drop the physical
                // block writer first, preserving sidecar-before-store ordering.
                drop(write_guard);
                return Err(err);
            }
        };
        if block_data.len() != resident_len {
            // The block is durable but the validated parent is no longer the resident tip.
            // Publishing it would pair the wrong height with this hash; restart rebuilds
            // the resident chain from the durable journals.
            let changed = Error::BlockHeightGap {
                expected_next_height: u64::try_from(block_data.len())
                    .unwrap_or(u64::MAX)
                    .saturating_add(1),
                actual_height,
            };
            drop(block_data);
            return Err(self.committed_recovery_failure(
                "resident chain changed during a durable block append",
                &changed,
            ));
        }
        block_data.push((block_hash, Some(block.clone())));
        Self::drop_persisted_blocks(
            &mut block_data,
            actual_height_usize,
            self.blocks_in_memory.get(),
            &mut self.resident_charges.lock(),
            &mut evicted.bodies,
        );
        self.remember_certificate(
            actual_height_usize,
            block_hash,
            block,
            witness.as_ref(),
            &mut evicted.certificates,
        );
        let new_len = block_data.len();
        self.set_block_height_index_entry(actual_height_usize, block_hash);
        // The append owner retains this exact durable body. Publish only its
        // complete canonical Network projection; retired merge carriers stay
        // incomplete regardless of separate physical sidecar publication.
        self.set_transaction_entrypoint_index_entry(actual_height_usize, block, new_len, witness);
        drop(block_data);

        self.append_debug_block_dump(block, &mut geometry_releases, &mut sidecar_releases);

        debug!(
            height = actual_height,
            new_len,
            ?block_hash,
            "stored block durably in Kura"
        );
        Ok(())
    }
    fn validate_next_or_existing_block(
        block_data: &[(
            HashOf<BlockHeader>,
            Option<iroha_data_model::block::SharedSignedBlock>,
        )],
        actual_height: u64,
        actual_height_usize: usize,
        block_hash: HashOf<BlockHeader>,
    ) -> Result<()> {
        let expected_next_height = u64::try_from(block_data.len())?.saturating_add(1);
        if actual_height < expected_next_height {
            let index = actual_height_usize.saturating_sub(1);
            if let Some((expected, _)) = block_data.get(index) {
                if *expected == block_hash {
                    return Ok(());
                }
                return Err(Error::BlockHeightConflict {
                    height: actual_height,
                    expected: *expected,
                    actual: block_hash,
                });
            }
        }
        if actual_height > expected_next_height {
            return Err(Error::BlockHeightGap {
                expected_next_height,
                actual_height,
            });
        }
        Ok(())
    }
    fn file_len_or_zero(path: &Path) -> Result<u64> {
        if path.as_os_str().is_empty() {
            return Ok(0);
        }
        match std::fs::metadata(path) {
            Ok(meta) => Ok(meta.len()),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(0),
            Err(err) => Err(Error::IO(err, path.to_path_buf())),
        }
    }
    #[cfg(any(not(windows), test))]
    fn write_atomic_synced_noclobber(&self, path: &Path, bytes: &[u8]) -> Result<bool> {
        self.write_atomic_synced_impl(path, bytes, false)
    }
    fn write_atomic_synced_impl(
        &self,
        path: &Path,
        bytes: &[u8],
        allow_replace: bool,
    ) -> Result<bool> {
        self.write_atomic_synced_impl_with_prefix(path, bytes, allow_replace, ".kura-sidecar-")
    }
    fn write_atomic_synced_impl_with_prefix(
        &self,
        path: &Path,
        bytes: &[u8],
        allow_replace: bool,
        temporary_prefix: &str,
    ) -> Result<bool> {
        self.durable_mutation_authorized()?;
        let parent = path.parent().ok_or_else(|| {
            Error::IO(
                std::io::Error::new(
                    ErrorKind::InvalidInput,
                    "atomic sidecar path has no parent directory",
                ),
                path.to_path_buf(),
            )
        })?;
        let (_, directory_before) = self.canonical_sidecar_directory(parent)?.ok_or_else(|| {
            Error::IO(
                std::io::Error::new(
                    ErrorKind::NotFound,
                    "atomic sidecar directory does not exist",
                ),
                parent.to_path_buf(),
            )
        })?;
        let mut temporary = tempfile::Builder::new()
            .prefix(temporary_prefix)
            .tempfile_in(parent)
            .map_err(|error| Error::IO(error, parent.to_path_buf()))?;
        let (_, directory_after_create) =
            self.canonical_sidecar_directory(parent)?.ok_or_else(|| {
                Error::IO(
                    std::io::Error::new(
                        ErrorKind::NotFound,
                        "atomic sidecar directory disappeared",
                    ),
                    parent.to_path_buf(),
                )
            })?;
        if !Self::sidecar_metadata_same_object(&directory_before, &directory_after_create) {
            return Err(Error::IO(
                std::io::Error::new(
                    ErrorKind::InvalidData,
                    "atomic sidecar directory changed while creating the temporary file",
                ),
                parent.to_path_buf(),
            ));
        }
        let temporary_metadata = secure_file_metadata::from_file(temporary.as_file())
            .map_err(|error| Error::IO(error, path.to_path_buf()))?;
        if !temporary_metadata.is_file() || !Self::sidecar_is_single_link(&temporary_metadata) {
            return Err(Error::IO(
                std::io::Error::new(
                    ErrorKind::InvalidData,
                    "atomic sidecar temporary path is not a single-link regular file",
                ),
                path.to_path_buf(),
            ));
        }
        temporary
            .as_file_mut()
            .write_all(bytes)
            .map_err(|error| Error::IO(error, path.to_path_buf()))?;
        temporary
            .as_file_mut()
            .flush()
            .map_err(|error| Error::IO(error, path.to_path_buf()))?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| Error::IO(error, path.to_path_buf()))?;
        #[cfg(test)]
        if self
            .fail_next_atomic_write_after_temporary_sync
            .swap(false, Ordering::Relaxed)
        {
            let (_temporary_file, temporary_path) = temporary
                .keep()
                .map_err(|error| Error::IO(error.error, path.to_path_buf()))?;
            return Err(Error::IO(
                std::io::Error::other(
                    "injected atomic publication failure after temporary fsync and before rename",
                ),
                temporary_path,
            ));
        }
        let (_, directory_before_persist) =
            self.canonical_sidecar_directory(parent)?.ok_or_else(|| {
                Error::IO(
                    std::io::Error::new(
                        ErrorKind::NotFound,
                        "atomic sidecar directory disappeared before rename",
                    ),
                    parent.to_path_buf(),
                )
            })?;
        if !Self::sidecar_metadata_same_object(&directory_before, &directory_before_persist) {
            return Err(Error::IO(
                std::io::Error::new(
                    ErrorKind::InvalidData,
                    "atomic sidecar directory changed before rename",
                ),
                parent.to_path_buf(),
            ));
        }
        let persisted = if allow_replace {
            temporary
                .persist(path)
                .map_err(|error| Error::IO(error.error, path.to_path_buf()))?
        } else {
            match temporary.persist_noclobber(path) {
                Ok(file) => file,
                Err(error) if error.error.kind() == ErrorKind::AlreadyExists => return Ok(false),
                Err(error) => return Err(Error::IO(error.error, path.to_path_buf())),
            }
        };
        #[cfg(test)]
        if FAIL_ATOMIC_WRITE_AFTER_RENAME.with(|slot| {
            let mut pending = slot.borrow_mut();
            if pending.as_deref() == Some(path) {
                pending.take();
                true
            } else {
                false
            }
        }) {
            return Err(Error::IO(
                std::io::Error::other("injected atomic publication failure after rename"),
                path.to_path_buf(),
            ));
        }
        persisted
            .sync_all()
            .map_err(|error| Error::IO(error, path.to_path_buf()))?;
        let persisted_metadata = secure_file_metadata::from_file(&persisted)
            .map_err(|error| Error::IO(error, path.to_path_buf()))?;
        let path_metadata = secure_file_metadata::from_path(path)
            .map_err(|error| Error::IO(error, path.to_path_buf()))?;
        let (_, directory_after_persist) =
            self.canonical_sidecar_directory(parent)?.ok_or_else(|| {
                Error::IO(
                    std::io::Error::new(
                        ErrorKind::NotFound,
                        "atomic sidecar directory disappeared after rename",
                    ),
                    parent.to_path_buf(),
                )
            })?;
        if !Self::sidecar_metadata_same_object(&directory_before, &directory_after_persist)
            || path_metadata.file_type().is_symlink()
            || !path_metadata.is_file()
            || !Self::sidecar_file_metadata_unchanged(&persisted_metadata, &path_metadata)
            || persisted_metadata.len() != u64::try_from(bytes.len())?
        {
            return Err(Error::IO(
                std::io::Error::new(
                    ErrorKind::InvalidData,
                    "atomic sidecar changed during durable rename",
                ),
                path.to_path_buf(),
            ));
        }
        sync_dir(parent).map_err(|err| Error::IO(err, parent.to_path_buf()))?;
        Ok(true)
    }
}

#[cfg(test)]
thread_local! {
    static FAIL_ATOMIC_WRITE_AFTER_RENAME: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    /// Runs once on this test thread inside its next block append: after the commit marker
    /// is durable, while the block store is still locked and the resident chain is not.
    static AFTER_DURABLE_APPEND: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}
