//! First local storage bindings for an authenticated, newly installed sparse checkpoint.
//! The original prefix owns the canonical history. No historical lane custody is inferred.

use super::*;
use crate::kura::{GeometryBindingRequest, checkpoint_prefix};

impl Kura {
    /// Only the catalog-only journal of a received prefix can require an initial binding.
    /// Bound stores always pass through ordinary recovery, including on the first retry.
    pub(crate) fn unbound_portable_geometry_height(&self) -> Result<Option<u64>> {
        let Some(height) = self.checkpoint_prefix_height() else {
            return Ok(None);
        };
        let _geometry = self.lane_geometry_lock.lock();
        let journal = self.read_lane_geometry_journal()?;
        Ok(journal
            .configured_primary_binding
            .is_none()
            .then_some(height))
    }

    /// The caller has authenticated State at H against its certified successor. Only a
    /// pristine published prefix ending at H+1 can create fresh local instances. Publish
    /// their journal last so an interrupted attempt can resume only exact empty storage.
    pub(crate) fn bind_portable_checkpoint_geometry(
        &self,
        configured_hash: Hash,
        request: &GeometryBindingRequest<'_>,
    ) -> Result<()> {
        self.durable_mutation_authorized()?;
        let (mut prune, mut canonical, mut geometry, mut sidecar) = (
            self.prune_lock.defer_notifications(),
            self.canonical_chain_lock.defer_notifications(),
            self.lane_geometry_lock.defer_notifications(),
            self.sidecar_lock.defer_notifications(),
        );
        let _prune = prune.lock();
        self.ensure_prune_recovery_not_required()?;
        let _canonical = canonical.lock();
        self.resolve_canonical_storage_before_mutation()?;
        let _geometry = geometry.lock();
        self.raw_geometry_claim.ensure_unclaimed()?;
        let _sidecar = sidecar.lock();
        self.durable_mutation_authorized()?;
        let height = request.transition_height;
        let mut journal = LaneGeometryJournal {
            configured_catalog_hash: Some(configured_hash),
            ..LaneGeometryJournal::default()
        };
        if self.checkpoint_prefix_height() != Some(height)
            || height.checked_add(1) != Some(u64::try_from(self.exact_durable_blocks_count()?)?)
            || !checkpoint_prefix::is_published(&self.store_root)?
            || self.read_lane_geometry_journal()? != journal
        {
            return Err(self.geometry_error(
                ErrorKind::InvalidData,
                "portable geometry requires the pristine published checkpoint and successor",
            ));
        }
        let predecessor = journal.encode();
        request.validate_additions_only(&BTreeSet::new())?;
        let previous = self.geometry_bindings(
            request.previous,
            request.previous_incarnations,
            request.previous_activation_heights,
        )?;
        let updated = self.geometry_bindings(
            request.updated,
            request.updated_incarnations,
            request.updated_activation_heights,
        )?;
        if previous.len() != 1 || previous.first() != updated.first() {
            return Err(self.geometry_error(
                ErrorKind::InvalidData,
                "portable geometry changed the configured H0 binding",
            ));
        }
        journal.configured_primary_binding = previous.first().cloned();
        // The local transition records installation at H. Preserve every actual activation
        // height and the exact lineage root authenticated from State.
        if previous != updated || request.previous_lineage_root != request.updated_lineage_root {
            let previous_catalog = geometry_catalog_fingerprint(&previous);
            let updated_catalog = geometry_catalog_fingerprint(&updated);
            let transition_id = geometry_transition_id(
                0,
                height,
                previous_catalog,
                request.previous_lineage_root,
                updated_catalog,
                request.updated_lineage_root,
            );
            let operations = updated
                .iter()
                .skip(1)
                .map(|binding| LaneGeometryOperation {
                    kind: LaneGeometryOperationKind::Create,
                    lane_id: binding.lane_id,
                    created: binding.clone(),
                })
                .collect();
            journal.records.push(LaneGeometryIntent {
                transition_id,
                transition_sequence: 0,
                transition_height: height,
                previous_catalog,
                previous_lineage_root: request.previous_lineage_root,
                updated_catalog,
                updated_lineage_root: request.updated_lineage_root,
                previous_bindings: previous,
                updated_bindings: updated.clone(),
                phase: LaneGeometryPhase::CatalogPublished,
                operations,
            });
        }
        self.validate_lane_geometry_journal(&journal)?;
        let bytes = prepared_journal::encode_bounded_geometry_journal(
            &self.store_root,
            &journal,
            MAX_GEOMETRY_JOURNAL_BYTES,
        )?;
        let mut retained = retained_journal::RetainedGeometryJournal::capture(self, bytes.len())?;
        if retained.predecessor() != Some(predecessor.as_slice()) {
            return Err(self.geometry_error(
                ErrorKind::InvalidData,
                "portable geometry journal changed before publication",
            ));
        }
        self.preflight_portable_lane_instances(&updated)?;
        for binding in &updated {
            self.prepare_journal_owned_lane_instance(
                binding,
                GeometryEvidencePolicy::AllowJournalIntentProvisioning,
            )?;
        }
        retained.persist(self, LaneGeometryPhase::CatalogPublished, &bytes)
    }

    /// Reject unrelated, nonempty or substituted instances before creating any files.
    fn preflight_portable_lane_instances(&self, bindings: &[LaneGeometryBinding]) -> Result<()> {
        let directory = self.store_root.join("blocks/instances");
        if !self.validate_path_kind(&directory, true)? {
            return Ok(());
        }
        let allowed = bindings
            .iter()
            .map(|binding| self.binding_blocks_path(binding))
            .collect::<BTreeSet<_>>();
        for entry in fs::read_dir(&directory).map_err(|e| Error::IO(e, directory.clone()))? {
            let path = entry.map_err(|e| Error::IO(e, directory.clone()))?.path();
            if !allowed.contains(&path) {
                return Err(self.geometry_error(
                    ErrorKind::InvalidData,
                    "portable geometry found an unrelated lane instance",
                ));
            }
        }
        for binding in bindings {
            let path = self.binding_blocks_path(binding);
            if self.validate_path_kind(&path, true)? {
                let marker = self.validate_path_kind(&path.join(MARKER_FILE_NAME), false)?;
                preflight_empty_block_store_without_marker(&path, Some(binding), marker)?;
                if marker {
                    self.require_exact_empty_journal_owned_storage_at(binding, &path)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::tests::{
        snapshot_read_budget_for_testing, strict_snapshot_read_for_custody_test,
        transferred_checkpoint_fixture,
    };
    use iroha_config::parameters::actual::{Nexus, Pipeline};

    #[test]
    fn portable_transfer_binds_only_verified_empty_instances_and_retries_before_publication() {
        std::thread::Builder::new()
            .stack_size(32 * 1024 * 1024)
            .spawn(|| {
                let fixture = transferred_checkpoint_fixture();
                let nexus = Nexus::default();
                let catalog = &nexus.configured_lane_catalog;
                let journal = fixture.kura.lane_geometry_journal_path();
                let baseline = fs::read(&journal).unwrap();
                // The source fixture already consumed this State's claim. It cannot authorize
                // a new local geometry installation on another caller's behalf.
                assert!(
                    fixture
                        .restored
                        .prepare_restored_configured_primary_geometry_anchor(catalog)
                        .is_err()
                );
                let read = |kura: &Arc<Kura>| {
                    let mut state = strict_snapshot_read_for_custody_test(
                        &fixture.snapshot_config.store_dir.resolve_relative_path(),
                        fixture.source.state(),
                        kura,
                        &fixture.key,
                        &snapshot_read_budget_for_testing(),
                        &|_| Ok(()),
                    )
                    .unwrap();
                    state.set_pipeline(Pipeline::default());
                    state.set_gov(fixture.source.state().gov.clone());
                    state
                };
                let mut state = read(&fixture.kura);
                let mut drift = state.gov.clone();
                drift.citizenship_bond_amount = 73_u64.into();
                state.set_gov(drift);
                assert!(
                    state
                        .prepare_restored_configured_primary_geometry_anchor(catalog)
                        .unwrap_err()
                        .to_string()
                        .contains("keyed State")
                );
                assert_eq!(fs::read(&journal).unwrap(), baseline);
                drop(state);
                let state = read(&fixture.kura);
                let instances = fixture.kura.store_root.join("blocks/instances");
                let unrelated = instances.join("unrelated");
                fs::create_dir_all(&unrelated).unwrap();
                assert!(
                    state
                        .prepare_restored_configured_primary_geometry_anchor(catalog)
                        .unwrap_err()
                        .to_string()
                        .contains("unrelated lane instance")
                );
                fs::remove_dir(unrelated).unwrap();
                FAIL_NEXT_GEOMETRY_INSTANCE_AFTER_FILES.with(|f| f.set(true));
                assert!(
                    state
                        .prepare_restored_configured_primary_geometry_anchor(catalog)
                        .unwrap_err()
                        .to_string()
                        .contains("after base files")
                );
                assert_eq!(fs::read(&journal).unwrap(), baseline);
                let instance = fs::read_dir(&instances)
                    .unwrap()
                    .next()
                    .unwrap()
                    .unwrap()
                    .path();
                let marker = instance.join(MARKER_FILE_NAME);
                assert!(!marker.exists());
                let data = instance.join(DATA_FILE_NAME);
                fs::write(&data, [1]).unwrap();
                assert!(
                    state
                        .prepare_restored_configured_primary_geometry_anchor(catalog)
                        .is_err()
                );
                assert_eq!(fs::read(&journal).unwrap(), baseline);
                assert_eq!(fs::read(&data).unwrap(), [1]);
                fs::write(&data, []).unwrap();
                drop(state);
                drop(fixture.restored);
                drop(fixture.kura);
                let open = || {
                    Kura::new_with_configured_lane_catalog(
                        &fixture.kura_config,
                        &nexus.lane_config,
                        catalog,
                    )
                };
                let (kura, _) = open().unwrap();
                let state = read(&kura);
                state
                    .prepare_restored_configured_primary_geometry_anchor(catalog)
                    .unwrap();
                state.restore_kura_lane_segments_from_nexus().unwrap();
                assert!(state.authenticate_restored_keyed_state().unwrap());
                assert!(marker.is_file());
                let published = fs::read(&journal).unwrap();
                assert_ne!(published, baseline);
                assert_eq!(kura.unbound_portable_geometry_height().unwrap(), None);
                drop(state);
                drop(kura);
                let (kura, _) = open().unwrap();
                let state = read(&kura);
                state
                    .prepare_restored_configured_primary_geometry_anchor(catalog)
                    .unwrap();
                state.restore_kura_lane_segments_from_nexus().unwrap();
                drop(state);
                drop(kura);
                // A bound journal is never authority to recreate lost durable storage.
                fs::remove_file(&marker).unwrap();
                assert!(open().is_err());
                assert!(!marker.exists());
                assert_eq!(fs::read(journal).unwrap(), published);
            })
            .unwrap()
            .join()
            .unwrap_or_else(|error| std::panic::resume_unwind(error));
    }
}
