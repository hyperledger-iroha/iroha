impl GovernanceDagSealedCheckpointStore for TestGovernanceDagCheckpointStore {
    fn handle(&self) -> &str {
        Self::HANDLE
    }

    fn qualification(&self) -> Result<GovernanceDagRuntimeProviderQualificationV1, String> {
        if self.qualification_refuse.load(Ordering::SeqCst) {
            return Err("checkpoint_credential=must-never-escape".to_owned());
        }
        Ok(Self::expected_qualification())
    }

    fn load(
        &self,
        slot: GovernanceDagSealedStateSlot,
    ) -> Result<Option<GovernanceDagSealedStateRecord>, String> {
        let state = self.state.lock().map_err(|_| "poisoned".to_owned())?;
        Ok(state.records[Self::slot_index(slot)].clone())
    }

    fn compare_and_swap(
        &self,
        slot: GovernanceDagSealedStateSlot,
        expected_revision: Option<[u8; 32]>,
        next: GovernanceDagSealedStateRecord,
    ) -> Result<(), String> {
        let index = Self::slot_index(slot);
        let mut state = self.state.lock().map_err(|_| "poisoned".to_owned())?;
        if state.records[index].as_ref().map(|record| record.revision) != expected_revision {
            return Err("compare-and-swap conflict".to_owned());
        }
        if next.generation <= state.generation_floors[index]
            || next.payload.is_empty()
            || !next.has_valid_revision(slot)
        {
            return Err("invalid or non-monotonic record".to_owned());
        }
        state.generation_floors[index] = next.generation;
        state.records[index] = Some(next);
        drop(state);
        if slot == GovernanceDagSealedStateSlot::ProducerCheckpoint
            && self
                .fail_after_next_checkpoint_cas
                .swap(false, Ordering::SeqCst)
        {
            return Err("ambiguous checkpoint CAS response".to_owned());
        }
        Ok(())
    }

    fn delete(
        &self,
        slot: GovernanceDagSealedStateSlot,
        expected_revision: [u8; 32],
    ) -> Result<(), String> {
        let index = Self::slot_index(slot);
        let mut state = self.state.lock().map_err(|_| "poisoned".to_owned())?;
        if state.records[index].as_ref().map(|record| record.revision) != Some(expected_revision) {
            return Err("delete conflict".to_owned());
        }
        state.records[index] = None;
        Ok(())
    }
}

#[derive(Debug)]
struct FailingRepairOrchestrator {
    calls: Arc<AtomicUsize>,
}

impl RepairOrchestrator for FailingRepairOrchestrator {
    fn rehydrate_missing_chunks(
        &self,
        _context: &native_repair_worker::NativeRepairExecutionContextV1,
        _manifest: &StoredManifest,
        _missing_chunks: &[ChunkFileRecord],
    ) -> Result<Vec<RepairChunkPayload>, RepairOrchestratorError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Err(RepairOrchestratorError::other(
            "simulated transient remote provider outage",
        ))
    }
}

#[derive(Debug, Default)]
struct RecordingPublisher {
    payloads: Mutex<Vec<Vec<u8>>>,
}

impl RecordingPublisher {
    fn attach_to(handle: &NodeHandle) -> Arc<Self> {
        let publisher = Arc::new(Self::default());
        let trait_publisher: Arc<dyn GovernancePublisher> = publisher.clone();
        handle.set_governance_publisher(trait_publisher);
        publisher
    }

    fn publish(&self, encoded: &[u8]) -> Result<(), GovernancePublishError> {
        let mut guard = self.payloads.lock().expect("publisher lock poisoned");
        guard.push(encoded.to_vec());
        Ok(())
    }

    fn take(&self) -> Vec<Vec<u8>> {
        let mut guard = self.payloads.lock().expect("publisher lock poisoned");
        guard.drain(..).collect()
    }
}

fn node_with_temp_storage() -> (TempDir, NodeHandle) {
    let (config, temp_dir) = storage_config_with_temp_dir();
    (temp_dir, NodeHandle::new(config))
}

fn node_with_recording_publisher() -> (TempDir, NodeHandle, Arc<RecordingPublisher>) {
    let (temp_dir, handle) = node_with_temp_storage();
    let publisher = RecordingPublisher::attach_to(&handle);
    (temp_dir, handle, publisher)
}

fn ingest_test_payload(
    handle: &NodeHandle,
    payload: &[u8],
    expectation: &str,
) -> (String, ManifestV1) {
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let manifest = manifest_builder_for_plan(payload, &plan)
        .pin_policy(PinPolicy::default())
        .build()
        .expect("manifest");
    let mut reader = payload;
    let manifest_id = handle
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect(expectation);
    (manifest_id, manifest)
}

fn read_auxiliary_checkpoint(config: &StorageConfig) -> (PathBuf, AuxiliaryRuntimeCheckpointV3) {
    let path = auxiliary_runtime_checkpoint_path(config.data_dir());
    let bytes = fs::read(&path).expect("read auxiliary checkpoint");
    let checkpoint = norito::decode_from_bytes(&bytes).expect("decode auxiliary checkpoint");
    (path, checkpoint)
}

fn write_tampered_auxiliary_checkpoint(path: &Path, checkpoint: &AuxiliaryRuntimeCheckpointV3) {
    let bytes = norito::to_bytes(checkpoint).expect("encode tampered checkpoint");
    write_local_checkpoint_atomic(path, &bytes).expect("write tampered checkpoint");
}

macro_rules! governance_publish_method {
    ($name:ident, $artifact:ty) => {
        fn $name(
            &self,
            _artifact: &$artifact,
            encoded: &[u8],
        ) -> Result<(), GovernancePublishError> {
            self.publish(encoded)
        }
    };
}

macro_rules! governance_publish_authorized_method {
    ($name:ident, $artifact:ty) => {
        fn $name(
            &self,
            _artifact: &$artifact,
            encoded: &[u8],
            _authorization: Option<&PrivacyPublicationAuthorizationV1>,
        ) -> Result<(), GovernancePublishError> {
            self.publish(encoded)
        }
    };
}

macro_rules! impl_governance_publisher {
    ($publisher:ty) => {
        impl GovernancePublisher for $publisher {
            governance_publish_method!(publish_deal_settlement, DealSettlementV1);
            governance_publish_method!(publish_pdp_archive, PdpGovernanceArchiveV1);
            governance_publish_method!(
                publish_por_challenge_publication,
                PorChallengePublicationV1
            );
            governance_publish_method!(publish_por_weekly_report, PorWeeklyReportV1);
            governance_publish_method!(publish_gc_audit_event, GcAuditEventV1);
            governance_publish_method!(publish_reconciliation_report, SorafsReconciliationReportV1);
            governance_publish_method!(publish_reputation_snapshot, SignedReputationSnapshotV1);
            governance_publish_method!(
                publish_moderation_ballot_event,
                SoraFsModerationBallotGovernanceEventV1
            );
            governance_publish_authorized_method!(
                publish_transparency_ledger_publication,
                ModerationLedgerCyclePublicationV1
            );
            governance_publish_method!(publish_proof_token_issuance, ProofTokenIssuanceV1);
            governance_publish_method!(publish_appeal_finance_report, SoraFsAppealFinanceReportV1);
            governance_publish_method!(
                publish_appeal_finance_weekly_rollup,
                SoraFsAppealFinanceWeeklyRollupV1
            );
            governance_publish_method!(
                publish_appeal_finance_settlement_receipt,
                SoraFsAppealFinanceSettlementReceiptV1
            );
        }
    };
}

impl_governance_publisher!(RecordingPublisher);

#[derive(Debug, Default)]
struct FailingPublisher {
    attempts: Mutex<usize>,
}

impl FailingPublisher {
    fn publish(&self, _encoded: &[u8]) -> Result<(), GovernancePublishError> {
        let mut guard = self.attempts.lock().expect("publisher lock poisoned");
        *guard += 1;
        Err(GovernancePublishError::other("simulated publish failure"))
    }

    fn attempts(&self) -> usize {
        *self.attempts.lock().expect("publisher lock poisoned")
    }
}

impl_governance_publisher!(FailingPublisher);
