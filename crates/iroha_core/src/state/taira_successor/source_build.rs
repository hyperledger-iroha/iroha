//! Build the State at A, the last archived block of the original Taira network.
//!
//! [`build_source_state`] repeats `build_state` of `state/deserialize_world.rs`. That function is
//! described by a formal model and keeps its text, and it cannot build this State: it reads the
//! newest block from the store, where the archived bodies are not readable as current blocks.
//! Exactly three places differ, each marked `Difference`. The test
//! `source_build_text_tests` compares every other line, in every test build.
//!
//! Only the opener in `state::taira_successor::source` reaches this file. The restore of a node
//! calls `build_state`, also in a build with the feature `taira-cut`.
//!
//! TODO: delete this file with the feature `taira-cut` after the adoption.

use super::*;

/// Whether a State of height `restored_tip` over this store ends at the last archived block.
///
/// The store is the private copy that ends at that block, or an empty temporary store when only
/// the root of the State is computed. The history owner has compared the tip with the archive.
fn at_taira_cut(kura: &Kura, durable_blocks: usize, restored_tip: usize) -> bool {
    if durable_blocks == 0 {
        return kura.is_temporary_staging();
    }
    restored_tip == durable_blocks
        && kura
            .taira_cut_tip()
            .is_some_and(|archived| usize::try_from(archived.height()).ok() == Some(durable_blocks))
}

pub(super) fn build_source_state(
    inputs: BuildStateInputs,
    allow_durable_recovery: bool,
    emergency_fast: bool,
) -> Result<Box<State>, MergeLedgerCommitError> {
    let BuildStateInputs {
        execution_budget,
        lane_manifests,
        canonical_runtime,
        native_execution_tip,
        world,
        block_hashes,
        transactions,
        commit_topology,
        prev_commit_topology,
        ivm,
        nexus,
        chain_id,
        network_id,
        nexus_runtime_restored_from_snapshot,
        kura,
        query_handle,
        #[cfg(feature = "telemetry")]
        telemetry,
    } = inputs;
    let native_execution_tip = match native_execution_tip {
        Some(original) => original,
        None => native_execution_tip::empty_cell(&execution_budget)?,
    };
    crate::smartcontracts::isi::multisig::validate_persisted_proposals(
        &world.view(),
        Some(&network_id),
    )
    .map_err(|error| match error {
        crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
            MergeLedgerCommitError::ExecutionStatePublication(format!(
                "restored multisig occurrence is not bound to the selected network: {error}"
            ))
        }
        crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
            MergeLedgerCommitError::ExecutionDeferred(reason)
        }
    })?;
    #[cfg(feature = "telemetry")]
    let telemetry_seed = telemetry.clone();
    validate_no_standalone_governance_state_for_typed_proposals_v1(&world).map_err(|error| {
        MergeLedgerCommitError::ExecutionStatePublication(format!(
            "restored standalone governance state is invalid: {error}"
        ))
    })?;
    validate_restored_crypto_policy(&world, block_hashes.committed_height())?;
    let initial_crypto = iroha_config::parameters::actual::Crypto::default();
    let da_receipt_cursors =
        PublicationRwLock::try_new(DaReceiptCursorIndex::default(), &execution_budget)
            .map_err(StateStorageAdmissionError::World)?;
    let da_shard_cursors =
        PublicationRwLock::try_new(DaShardCursorIndex::default(), &execution_budget)
            .map_err(StateStorageAdmissionError::World)?;
    let restored_height = u64::try_from(block_hashes.committed_height()).map_err(|error| {
        MergeLedgerCommitError::ExecutionStatePublication(format!(
            "restored committed height does not fit the Parliament height domain: {error}"
        ))
    })?;
    crate::smartcontracts::isi::sorafs_moderation::validate_persisted_moderation_schema_v1(
        &world.view(),
    )
    .map_err(|error| {
        MergeLedgerCommitError::ExecutionStatePublication(format!(
            "incompatible persisted SoraFS moderation V1 policy/appeal/anchor/case state; regenerate first-release genesis and snapshots: {error}"
        ))
    })?;
    {
        // Preserve the global State view lock order even though restoration is single-threaded.
        let committed_block_hashes = block_hashes.view();
        let world_view = world.view();
        crate::smartcontracts::isi::sorafs_moderation::validate_persisted_moderation_anchor_history_v1(
            &world_view,
            &committed_block_hashes,
        )
        .map_err(|error| {
            MergeLedgerCommitError::ExecutionStatePublication(format!(
                "restored SoraFS moderation sortition anchors are not bound to committed block history: {error}"
            ))
        })?;
    }
    validate_sorafs_authority_versions(&world, &network_id, restored_height, &execution_budget)?;
    validate_parliament_anonymous_tables(
        &world,
        &chain_id,
        &network_id,
        restored_height,
        &execution_budget,
    )?;
    if !emergency_fast {
        validate_tle_ovn_snapshot_network_v1(&world, &network_id)
            .map_err(MergeLedgerCommitError::ExecutionStatePublication)?;
        for (proposal_id, proposal) in world.governance_proposals.view().iter() {
            if let Some(reason) = proposal.first_release_exact_json_u64_invariant_error() {
                return Err(MergeLedgerCommitError::ExecutionStatePublication(format!(
                    "restored governance proposal {} violates the first-release JSON number invariant: {reason}",
                    hex::encode(proposal_id),
                )));
            }
            if proposal.created_height > restored_height {
                return Err(MergeLedgerCommitError::ExecutionStatePublication(format!(
                    "restored governance proposal {} was created at future height {} beyond committed height {restored_height}",
                    hex::encode(proposal_id),
                    proposal.created_height,
                )));
            }
        }
        let world_view = world.view();
        for (governance_attempt_id, attempt) in world.parliament_attempts.view().iter() {
            let transcript_height =
                crate::smartcontracts::isi::sorafs_authority::retained_attempt_validation_height(
                    &world_view,
                    attempt.proposal_content_id(),
                    restored_height,
                );
            attempt
                .validate_restored_height_v1(transcript_height)
                .map_err(|error| {
                    MergeLedgerCommitError::ExecutionStatePublication(format!(
                        "restored Parliament attempt {governance_attempt_id:?} has impossible lifecycle state at committed height {restored_height}: {error}"
                    ))
                })?;
        }
    }
    let canonical_query_index_status = {
        (restored_height > 0).then(|| QueryIndexStatus {
            indexed_height: restored_height,
            indexed_block_hash: block_hashes.view().last().copied(),
        })
    };
    let LoadedStateJournals {
        query_index: query_index_journal,
        query_projection_checkpoint: query_projection_checkpoint_journal,
    } = load_state_journals(&kura, canonical_query_index_status, allow_durable_recovery);
    let active_runtime = allow_durable_recovery && !emergency_fast;
    let mut pipeline = default_pipeline();
    pipeline.ivm_execution_max_bytes = execution_budget.limit_bytes();
    let pipeline_parallelism = if active_runtime {
        PipelineParallelism::new(&pipeline)
    } else {
        PipelineParallelism::inert(&pipeline)
    };
    let stateless_cache_cap = pipeline.stateless_cache_cap;
    let pipeline_cache_size = pipeline.cache_size;
    let tiered_backend = Arc::new(PublicationMutex::new(TieredStateBackend::default()));
    let tiered_snapshot_worker = if active_runtime {
        TieredSnapshotWorker::new(
            Arc::clone(&tiered_backend),
            #[cfg(feature = "telemetry")]
            Some(telemetry_seed.clone()),
        )
    } else {
        TieredSnapshotWorker::inert(
            Arc::clone(&tiered_backend),
            #[cfg(feature = "telemetry")]
            None,
        )
    };
    let durable_blocks = kura.exact_durable_blocks_count().map_err(|error| {
        MergeLedgerCommitError::ExecutionStatePublication(format!(
            "failed to read the exact durable Kura boundary: {error}"
        ))
    })?;
    let restored_tip = usize::try_from(restored_height).map_err(|error| {
        MergeLedgerCommitError::ExecutionStatePublication(format!(
            "restored committed height does not fit this host: {error}"
        ))
    })?;
    // Difference 1: the State may be ahead of an empty temporary store, and nowhere else.
    if !at_taira_cut(&kura, durable_blocks, restored_tip) {
        return Err(MergeLedgerCommitError::ExecutionStatePublication(format!(
            "restored committed height {restored_tip} over {durable_blocks} stored blocks is not the end of the original Taira archive"
        )));
    }
    // Difference 2: the last archived body is not readable as a current block. The opener
    // installs its audited header as soon as this function returns.
    let latest_block_header = None;
    let evidence_preparation_bytes = nexus.storage.consensus_evidence_preparation_bytes;
    let stake_index_bytes = nexus.storage.consensus_stake_index_bytes;
    let mut state = Box::new(State {
        world,
        block_hashes,
        latest_block_header: PublicationRwLock::try_new(latest_block_header, &execution_budget)
            .map_err(StateStorageAdmissionError::World)?,

        transactions,
        commit_topology,
        prev_commit_topology,
        da_commitments: PublicationRwLock::try_new(DaCommitmentStore::default(), &execution_budget)
            .map_err(StateStorageAdmissionError::World)?,
        da_confidential_compute: PublicationRwLock::try_new(
            ConfidentialComputeStore::default(),
            &execution_budget,
        )
        .map_err(StateStorageAdmissionError::World)?,
        da_receipt_cursors,
        da_shard_cursors,
        da_shard_cursor_persistor: DaShardCursorJournalPersistor::new(),
        query_index_journal: parking_lot::RwLock::new(query_index_journal),
        query_index_journal_persistence_lock: parking_lot::Mutex::new(()),
        query_projection_checkpoint_journal: parking_lot::RwLock::new(
            query_projection_checkpoint_journal,
        ),
        query_projection_checkpoint_journal_persistence_lock: parking_lot::Mutex::new(()),
        da_pin_intents: PublicationRwLock::try_new(DaPinStore::default(), &execution_budget)
            .map_err(StateStorageAdmissionError::World)?,

        lane_manifests: PublicationRwLock::try_new(lane_manifests, &execution_budget)
            .map_err(StateStorageAdmissionError::World)?,
        provisional_emergency_lane_manifests_consumed: false,
        lane_privacy_registry: PublicationRwLock::try_new(
            LanePrivacyRegistry::empty(),
            &execution_budget,
        )
        .map_err(StateStorageAdmissionError::World)?,
        lane_compliance: parking_lot::RwLock::new(None),
        da_index_hydration_fence: parking_lot::Mutex::new(()),
        da_indexes_hydrated: PublicationRwLock::try_new(None, &execution_budget)
            .map_err(StateStorageAdmissionError::World)?,
        ivm,
        kura,
        query_handle,
        oracle: default_oracle(),
        pipeline,
        pipeline_parallelism,
        soracloud_runtime: parking_lot::RwLock::new(None),
        stateless_validation_cache: parking_lot::Mutex::new(StatelessValidationCache::new(
            stateless_cache_cap,
        )),
        pq_beacon_staging: Default::default(),
        c10_event_blocks: Default::default(),
        trigger_ivm_cache: parking_lot::Mutex::new(IvmCache::with_prepared_contract_cache(
            pipeline_cache_size,
            PreparedContractCache::with_execution_budget(
                pipeline_cache_size,
                execution_budget.clone(),
            ),
        )),
        finality_prefix_checkpoints:
            crate::sumeragi::certified_chain::FinalityPrefixCheckpoints::new(),
        ivm_execution_budget: execution_budget.clone(),
        pipeline_ivm_prepared_cache: PublicationRwLock::try_new(
            PreparedContractCache::with_execution_budget(
                pipeline_cache_size,
                execution_budget.clone(),
            ),
            &execution_budget,
        )
        .map_err(StateStorageAdmissionError::World)?,
        crypto: PublicationRwLock::try_new(Arc::new(initial_crypto.clone()), &execution_budget)
            .map_err(StateStorageAdmissionError::World)?,
        nexus: PublicationRwLock::try_new(nexus, &execution_budget)
            .map_err(StateStorageAdmissionError::World)?,
        canonical_runtime,
        native_execution_tip,
        // Decoded claims cannot recreate original pre-tail journal custody.
        native_world_cut: parking_lot::Mutex::new(None),
        keyed_versions: parking_lot::Mutex::default(),
        runtime_checkpoint_capture: Default::default(),
        nexus_runtime_restored_from_snapshot,
        nexus_storage_budget_last_check_height: AtomicU64::new(0),
        native_evidence_admission: parking_lot::Mutex::new(
            crate::sumeragi::evidence::admission::AdmissionCache::default(),
        ),
        evidence_preparation_budget: iroha_allocation::AllocationBudget::new(
            evidence_preparation_bytes,
        ),
        stake_index_budget: iroha_allocation::AllocationBudget::new(stake_index_bytes),
        tiered_backend: Arc::clone(&tiered_backend),
        tiered_snapshot_worker,
        fraud_monitoring: default_fraud_monitoring_cfg(),
        zk: default_zk(),
        gov: default_governance(),
        content: default_content_cfg(),
        settlement: iroha_config::parameters::actual::Settlement::default(),
        settlement_engine: SettlementEngine::new_roadmap_default(),
        chain_id,
        network_id,
        #[cfg(feature = "telemetry")]
        telemetry,
        lane_lifecycle_lock: PublicationMutex::default(),
        geometry_publication: parking_lot::Mutex::new(None),
        tiered_startup_geometry: None,

        state_commit_lock: Arc::new(PublicationMutex::default()),
        state_write_lock: PublicationMutex::try_new((), &execution_budget)
            .map_err(StateStorageAdmissionError::World)?,
        view_generation: AtomicU64::new(0),
        publication_notify: tokio::sync::Notify::new(),
        view_lock_contention_log: parking_lot::Mutex::new(ViewLockContentionLog::default()),
        native_pending_evidence: parking_lot::Mutex::new(
            crate::sumeragi::evidence::NativeEvidencePool::default(),
        ),
    });
    if !emergency_fast {
        // Restore effective manifests from the caller's frozen startup sources before
        // any State view or derived index can observe the committed runtime catalog.
        let projection = {
            let runtime = state.canonical_runtime.view();
            let world = state.world.view();
            state.project_canonical_runtime(runtime.get(), &world)
        }
        .map_err(|error| MergeLedgerCommitError::ExecutionStatePublication(error.to_string()))?;
        // The read projection above owns no privacy copy. Admit exactly once
        // after its physical read guards retire and before either installation.
        let privacy = LanePrivacyRegistry::try_from_manifest_registry(
            &projection.manifests,
            &state.ivm_execution_budget(),
        )
        .map_err(MergeLedgerCommitError::ExecutionDeferred)?;
        *state.lane_manifests.get_mut() = projection.manifests;
        *state.lane_privacy_registry.get_mut() = privacy;
    }
    validate_runtime_retirement_roots(&state)?;
    child_runtime_snapshot::validate_identity(&state)?;
    // Difference 3: the check of the evidence rows and of the SCCP records reads a current block
    // after the archive. The opener refuses every row and replays the archived records itself.
    crate::validation_fee::validate_persisted_policy_registry_runtime_v1(
        &state.view(),
        restored_height,
    )
    .map_err(|error| match error {
        crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
            MergeLedgerCommitError::ExecutionStatePublication(format!(
                "restored validation-fee policy registry is invalid: {error}"
            ))
        }
        crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
            MergeLedgerCommitError::ExecutionDeferred(reason)
        }
    })?;
    state
        .world
        .validate_retained_mandatory_sources()
        .map_err(|error| match error {
            crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                MergeLedgerCommitError::ExecutionDeferred(reason)
            }
            crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
                MergeLedgerCommitError::ExecutionStatePublication(error)
            }
        })?;
    state
        .finalize_snapshot_derived_state_indexes(emergency_fast)
        .map_err(|error| match error {
            crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
                MergeLedgerCommitError::ExecutionStatePublication(error)
            }
            crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                MergeLedgerCommitError::ExecutionDeferred(reason)
            }
        })?;
    #[cfg(feature = "sm")]
    if active_runtime {
        Sm2PublicKey::set_default_distid(initial_crypto.sm2_distid_default.clone())
            .expect("sm2_distid_default must be valid");
    }
    #[cfg(feature = "telemetry")]
    if !emergency_fast {
        let view = state.world.governance_proposals.view();
        let records: Vec<_> = view.iter().map(|(id, rec)| (*id, rec.status)).collect();
        telemetry_seed.seed_governance_proposals(records);
        let (status_counts, stage_counts) = state
            .world
            .parliament_attempt_counts
            .view()
            .get()
            .telemetry_counts();
        telemetry_seed.set_parliament_attempt_counts(status_counts, stage_counts);
        let citizens_total = u64::try_from(state.world.citizens.view().iter().count())
            .expect("Parliament citizen count must fit into u64");
        telemetry_seed.record_citizens_total(citizens_total);
    }
    // Native node preparation owns durable replay. Restoring a snapshot does not
    // activate an independent legacy merge-ledger or finality-sidecar recovery path.
    Ok(state)
}

#[cfg(test)]
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_state_restores_ahead_of_its_store_only_at_the_end_of_the_archive() {
    let cut = crate::state::native_execution_tip::taira_cut_fixture::CutStore::new();
    assert!(at_taira_cut(cut.kura(), 3, 3));
    for (blocks, tip) in [(2, 2), (4, 4), (3, 2), (3, 4), (2, 3)] {
        assert!(!at_taira_cut(cut.kura(), blocks, tip), "{blocks} {tip}");
    }
    let empty = Kura::blank_kura_for_testing();
    assert!(at_taira_cut(&empty, 0, 3));
    assert!(!at_taira_cut(&empty, 3, 3));
}
