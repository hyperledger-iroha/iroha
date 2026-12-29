fn test_source_material(
    payload: Vec<u8>,
) -> (
    node::FinalizedProviderIngestAuthorizationV1,
    manifest::ManifestV1,
    sorafs_car::CarBuildPlan,
) {
    let plan = sorafs_car::CarBuildPlan::single_file(&payload).expect("build source plan");
    let car_stats = sorafs_car::CarWriter::new(&plan, &payload)
        .expect("prepare source CAR")
        .write_to(std::io::sink())
        .expect("compute source CAR");
    let root_cid = car_stats
        .root_cids
        .first()
        .cloned()
        .expect("source CAR root");
    let manifest = manifest::ManifestBuilder::new()
        .root_cid(root_cid.clone())
        .dag_codec(manifest::DagCodecId(car_stats.dag_codec))
        .chunking_from_profile(
            sorafs_chunker::ChunkProfile::DEFAULT,
            manifest::BLAKE3_256_MULTIHASH_CODE,
        )
        .chunk_digest_sha3_256(sorafs_car::compute_chunk_plan_digest_sha3(&plan.chunks))
        .por_root(sorafs_car::compute_por_root(&payload, &plan).expect("derive source PoR root"))
        .content_length(plan.content_length)
        .car_digest(*car_stats.car_archive_digest.as_bytes())
        .car_size(car_stats.car_size)
        .pin_policy(manifest::PinPolicy::default())
        .build()
        .expect("build source manifest");
    let manifest_digest = *manifest
        .digest()
        .expect("digest source manifest")
        .as_bytes();
    let chunker_handle = format!(
        "{}.{}@{}",
        manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
    );
    let authorization = node::FinalizedProviderIngestAuthorizationV1::from_finalized_state(
        7,
        [0x77; 32],
        [0x99; 32],
        [0x88; 32],
        manifest_digest,
        root_cid,
        chunker_handle,
        manifest.chunk_digest_sha3_256,
        manifest.por_root,
        manifest.content_length,
    )
    .expect("build source authorization");
    (authorization, manifest, plan)
}

fn source_catalog(
    timeout: Duration,
    max_content_bytes: u64,
    max_concurrent_streams: u32,
) -> Bindings {
    Bindings::qualified_provider_ingest_source_for_test(
        "server-test-chain",
        TEST_SOURCE_HANDLE,
        5,
        [0xB1; 32],
        ProviderIngestSourceLimitsV1 {
            operation_timeout_ms: u64::try_from(timeout.as_millis())
                .expect("test timeout fits u64"),
            max_content_bytes,
            max_source_providers: 8,
            max_concurrent_streams,
        },
    )
}

fn qualified_catalog(slot: Slot, handle: &str, revision: u64) -> Bindings {
    Bindings::qualified_for_test(
        "server-test-chain",
        slot,
        handle,
        revision,
        TEST_POLICY_DIGEST,
    )
}

fn signer_catalog() -> Bindings {
    qualified_catalog(Slot::GovernanceDagSigner, TEST_SIGNER_HANDLE, 7)
}

fn transparency_catalog() -> Bindings {
    Bindings::qualified_evidence_viewer_transparency_publisher_for_test(
        "server-test-chain",
        TEST_EVIDENCE_TRANSPARENCY_PUBLISHER_HANDLE,
        7,
        TEST_POLICY_DIGEST,
        TEST_SIGNER_KEY,
    )
}

fn transparency_body() -> evidence_transparency::EvidenceViewerTransparencyHeadBodyV1 {
    evidence_transparency::EvidenceViewerTransparencyHeadBodyV1 {
        version: evidence_transparency::EVIDENCE_VIEWER_TRANSPARENCY_HEAD_VERSION_V1,
        generation: 1,
        predecessor_head_digest: None,
        operation_id: [0x81; 32],
        source_checkpoint_anchor: evidence_viewer::EvidenceViewerSignedCheckpointAnchorV1 {
            version: evidence_viewer::EVIDENCE_VIEWER_CHECKPOINT_VERSION_V1,
            checkpoint_generation: 1,
            predecessor_checkpoint_revision: None,
            predecessor_checkpoint_digest: None,
            checkpoint_digest: [0x82; 32],
            receipt_count: 0,
            chain_head: None,
            compaction_archive_head_digest: None,
            checkpoint_store_handle: "sealed://sorafs/evidence-viewer/checkpoint-primary"
                .to_owned(),
            checkpoint_store_revision: 9,
            checkpoint_store_policy_digest: [0x83; 32],
            signer_handle: "hsm://sorafs/evidence-viewer/receipts-primary".to_owned(),
            signer_public_key: TEST_SIGNER_KEY,
            signature: [0x84; 64],
        },
        source_compaction_archive_head: None,
        source_predecessor: None,
        source_page_limit: 256,
        source_has_more: false,
        receipt_cursor: None,
        source_projection_digest: [0x85; 32],
        publisher_handle: TEST_EVIDENCE_TRANSPARENCY_PUBLISHER_HANDLE.to_owned(),
        publisher_revision: 7,
        publisher_policy_digest: TEST_POLICY_DIGEST,
        publisher_public_key: TEST_SIGNER_KEY,
    }
}

fn request_auth_catalog() -> Bindings {
    Bindings::qualified_governance_request_auth_for_test(
        "server-test-chain",
        Slot::GovernanceDagIpfsAuthenticator,
        TEST_IPFS_AUTH_HANDLE,
        7,
        TEST_POLICY_DIGEST,
        request_auth_public_key(),
        1024,
    )
}

fn native_catalog() -> Bindings {
    use torii::SorafsNativeTransactionSignerRoleV1 as Role;

    Bindings::qualified_native_transaction_signers_for_test(
        "server-test-chain",
        [
            (
                Slot::ProofOutcomeTransactionSigner,
                NativeSigner::exact(Role::ProofOutcome).binding(),
            ),
            (
                Slot::RepairTransactionSigner,
                NativeSigner::exact(Role::Repair).binding(),
            ),
            (
                Slot::ReserveTransactionSigner,
                NativeSigner::exact(Role::Reserve).binding(),
            ),
            (
                Slot::OrderbookTransactionSigner,
                NativeSigner::exact(Role::Orderbook).binding(),
            ),
        ],
    )
}

fn proof_signer_catalog() -> Bindings {
    let signer = NativeSigner::exact(torii::SorafsNativeTransactionSignerRoleV1::ProofOutcome);
    Bindings::qualified_native_transaction_signers_for_test(
        "server-test-chain",
        [(Slot::ProofOutcomeTransactionSigner, signer.binding())],
    )
}

fn native_backends() -> Backends {
    use torii::SorafsNativeTransactionSignerRoleV1 as Role;

    Backends::new()
        .with_proof_outcome_transaction_signer(Arc::new(NativeSigner::exact(Role::ProofOutcome)))
        .with_repair_transaction_signer(Arc::new(NativeSigner::exact(Role::Repair)))
        .with_reserve_transaction_signer(Arc::new(NativeSigner::exact(Role::Reserve)))
        .with_orderbook_transaction_signer(Arc::new(NativeSigner::exact(Role::Orderbook)))
}

fn native_payload_for_chain(chain_id: &str, authority: AccountId) -> TransactionPayload {
    TransactionBuilder::new(
        chain_id
            .parse::<model::ChainId>()
            .expect("native signer test chain id must be canonical"),
        authority,
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .into_payload()
    .expect("build native signer test payload")
}

fn native_payload(authority: AccountId) -> TransactionPayload {
    native_payload_for_chain("server-test-chain", authority)
}

fn native_sign_request(
    state: &ServerState,
    request_id: u64,
    payload: &TransactionPayload,
) -> Operation {
    let encoded = encode_native_transaction_payload(payload).expect("encode native signer payload");
    OperationFixture::for_state(state, TEST_SESSION_ID)
        .request(request_id, NATIVE_SIGN, encoded)
        .expect("seal native signer request")
}

fn completion_keypair() -> iroha_crypto::KeyPair {
    ed25519_keypair(0x42)
}

const fn provider_ingest_completion_test_policy()
-> model::sorafs::pin_registry::ProviderIngestCompletionSignerPolicyV1 {
    model::sorafs::pin_registry::ProviderIngestCompletionSignerPolicyV1 {
        policy_id: [0xA1; 32],
        revision: 1,
        predecessor_digest: None,
        policy_digest: [0xA2; 32],
    }
}

const fn provider_ingest_completion_test_cursor() -> node::ProviderIngestFinalizedCursorV1 {
    node::ProviderIngestFinalizedCursorV1 {
        height: 17,
        block_hash: [0x17; 32],
    }
}

fn completion_context(owner: AccountId) -> node::ProviderIngestCompletionSignerResolutionContextV1 {
    node::ProviderIngestCompletionSignerResolutionContextV1::new(
        owner,
        provider_ingest_completion_test_policy(),
        3,
        provider_ingest_completion_test_cursor(),
    )
}

fn completion_instruction(owner: AccountId) -> model::isi::sorafs::CompleteReplicationOrder {
    model::isi::sorafs::CompleteReplicationOrder {
        order_id: model::sorafs::pin_registry::ReplicationOrderId::new([0x11; 32]),
        provider_id: model::sorafs::capacity::ProviderId::new([0x22; 32]),
        completion_epoch: 9,
        expected_authority: model::sorafs::pin_registry::ProviderIngestCompletionAuthorityV1::new(
            owner,
            provider_ingest_completion_test_policy(),
        ),
        expected_assignment_revision: 3,
        finalized_anchor: model::sorafs::pin_registry::ProviderIngestFinalizedAnchorV1 {
            height: provider_ingest_completion_test_cursor().height,
            block_hash: provider_ingest_completion_test_cursor().block_hash,
        },
    }
}

fn completion_payload_with_executable(
    chain_id: &str,
    authority: AccountId,
    executable: Executable,
) -> TransactionPayload {
    TransactionBuilder::new(
        chain_id
            .parse::<model::ChainId>()
            .expect("provider-ingest test chain id must be canonical"),
        authority,
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(executable)
    .into_payload()
    .expect("build provider-ingest completion payload")
}

fn completion_payload_with_instruction(
    chain_id: &str,
    authority: AccountId,
    instruction: InstructionBox,
) -> TransactionPayload {
    completion_payload_with_executable(
        chain_id,
        authority,
        Executable::Instructions(vec![instruction].into()),
    )
}

fn completion_payload(owner: AccountId) -> TransactionPayload {
    let completion = completion_instruction(owner.clone());
    completion_payload_with_instruction("server-test-chain", owner, completion.into())
}

#[track_caller]
fn assert_completion(
    payload: &TransactionPayload,
    context: &node::ProviderIngestCompletionSignerResolutionContextV1,
    expected: Result<(), BrokerError>,
) {
    assert_eq!(
        ensure_provider_ingest_completion_payload(payload, context, "server-test-chain"),
        expected
    );
}

#[track_caller]
fn assert_completion_instruction(
    payload_owner: &AccountId,
    context: &node::ProviderIngestCompletionSignerResolutionContextV1,
    instruction: model::isi::sorafs::CompleteReplicationOrder,
    expected: BrokerError,
) {
    let payload = completion_payload_with_instruction(
        "server-test-chain",
        payload_owner.clone(),
        instruction.into(),
    );
    assert_completion(&payload, context, Err(expected));
}

fn completion_payload_bytes(binding: &Binding, payload: &TransactionPayload) -> Vec<u8> {
    let limit = binding
        .provider_ingest_max_signed_transaction_bytes
        .and_then(|limit| usize::try_from(limit).ok())
        .expect("provider-ingest signed transaction ceiling fits usize");
    encode_canonical(payload, limit).expect("encode provider-ingest completion payload")
}

fn moderation_signer_catalog() -> Bindings {
    qualified_catalog(
        Slot::ModerationTransactionSigner,
        TEST_MODERATION_TRANSACTION_SIGNER_HANDLE,
        7,
    )
}

fn moderation_signer_payload() -> TransactionPayload {
    let public_key = ModerationSigner::exact().keypair().public_key().clone();
    native_payload(AccountId::new(public_key))
}

fn moderation_signer_state(
    signer: Arc<dyn moderation_runtime::ModerationSignedTransactionSignerV1>,
) -> ServerState {
    prepared_state(
        &moderation_signer_catalog(),
        Backends::new().with_moderation_transaction_signer(signer),
    )
}

struct ModerationSignerFixture {
    signer: Arc<ModerationSigner>,
    state: ServerState,
    payload: TransactionPayload,
}

impl ModerationSignerFixture {
    fn new(mode: ModerationSignerMode) -> Self {
        let signer = Arc::new(ModerationSigner::exact().with_mode(mode));
        let state = moderation_signer_state(signer.clone());
        Self {
            signer,
            state,
            payload: moderation_signer_payload(),
        }
    }

    fn operation(&self, request_id: u64, payload: &TransactionPayload) -> Operation {
        OperationFixture::for_state(&self.state, TEST_SESSION_ID)
            .request(
                request_id,
                NATIVE_SIGN,
                encode_native_transaction_payload(payload).expect("encode moderation payload"),
            )
            .expect("seal moderation signer request")
    }
}

fn delivery_handle(slot: Slot) -> &'static str {
    match slot {
        Slot::ModerationSettlementHandoff => TEST_MODERATION_SETTLEMENT_HANDLE,
        Slot::ModerationPublicationHandoff => TEST_MODERATION_PUBLICATION_HANDLE,
        Slot::ModerationPanelNotification => TEST_MODERATION_PANEL_HANDLE,
        _ => panic!("slot is not a moderation delivery boundary"),
    }
}

fn delivery_catalog(slot: Slot) -> Bindings {
    qualified_catalog(slot, delivery_handle(slot), 7)
}

fn make_handoff_request(
    kind: moderation::ModerationTerminalHandoffKindV1,
) -> moderation_runtime::ModerationDurableHandoffRequestV1 {
    let handoff = moderation::ModerationTerminalHandoffV1 {
        handoff_id: [0x31; 32],
        kind,
        case_id: "case-1".to_owned(),
        round_id: "round-1".to_owned(),
        outcome_digest: [0x32; 32],
        finalized_cursor: moderation::ModerationFinalizedCursorV1 {
            height: 7,
            block_hash: [0x44; 32],
        },
    };
    let canonical_handoff =
        norito::to_bytes(&handoff).expect("encode canonical moderation handoff");
    moderation_runtime::ModerationDurableHandoffRequestV1 {
        handoff,
        canonical_handoff,
    }
}

fn make_panel_request() -> moderation_runtime::ModerationDurablePanelNotificationRequestV1 {
    let recipient_key = ed25519_keypair(0x73);
    let notification = moderation::ModerationPanelNotificationV1 {
        notification_id: [0x51; 32],
        source_operation_id: [0x52; 32],
        scope_digest: [0x53; 32],
        kind: moderation::ModerationPanelNotificationKindV1::PrimaryAssignment,
        recipient: AccountId::new(recipient_key.public_key().clone()),
        finalized_event_cursor: moderation::ModerationFinalizedEventCursorV1 {
            sequence: 1,
            block_height: 7,
            block_hash: [0x54; 32],
            event_index: 0,
        },
        source_occurred_at_unix_ms: 1_000,
    };
    let canonical_notification =
        norito::to_bytes(&notification).expect("encode canonical panel notification");
    moderation_runtime::ModerationDurablePanelNotificationRequestV1 {
        notification,
        canonical_notification,
        lease_expires_at_unix_ms: 2_000,
        attempt: 1,
        attempt_limit: 3,
    }
}

fn encode_handoff_request(
    request: &moderation_runtime::ModerationDurableHandoffRequestV1,
    slot: Slot,
) -> Vec<u8> {
    let wire = moderation_handoff_request_to_wire(request, slot.wire_id())
        .expect("project moderation handoff request");
    encode_canonical(&wire, HANDOFF_FRAME).expect("encode moderation handoff request")
}

fn encode_panel_request(
    request: &moderation_runtime::ModerationDurablePanelNotificationRequestV1,
) -> Vec<u8> {
    let wire = moderation_panel_notification_request_to_wire(request)
        .expect("project moderation panel request");
    encode_canonical(&wire, PANEL_FRAME).expect("encode moderation panel request")
}

fn make_handoff_state(
    slot: Slot,
    boundary: Arc<dyn moderation_runtime::ModerationDurableHandoffBoundaryV1>,
) -> ServerState {
    let backends = match slot {
        Slot::ModerationSettlementHandoff => {
            Backends::new().with_moderation_settlement_handoff(boundary)
        }
        Slot::ModerationPublicationHandoff => {
            Backends::new().with_moderation_publication_handoff(boundary)
        }
        _ => panic!("slot is not a moderation handoff boundary"),
    };
    prepared_state(&delivery_catalog(slot), backends)
}

fn make_panel_state(
    boundary: Arc<dyn moderation_runtime::ModerationDurablePanelNotificationBoundaryV1>,
) -> ServerState {
    prepared_state(
        &delivery_catalog(Slot::ModerationPanelNotification),
        Backends::new().with_moderation_panel_notification(boundary),
    )
}

struct OperationFixture {
    session_id: [u8; 32],
    binding: Binding,
    metadata_digest: [u8; 32],
}

struct BoundOp<'a> {
    state: &'a ServerState,
    envelope: OperationFixture,
    operation: u16,
    frame_limit: usize,
    label: &'static str,
}

impl OperationFixture {
    fn for_state(state: &ServerState, session_id: [u8; 32]) -> Self {
        Self::new(
            session_id,
            state.catalog[0].clone(),
            state.observations[0].metadata_digest,
        )
    }

    fn for_binding(binding: Binding) -> Self {
        let metadata_digest = observation(&binding).metadata_digest;
        Self::new(TEST_SESSION_ID, binding, metadata_digest)
    }

    fn new(session_id: [u8; 32], binding: Binding, metadata_digest: [u8; 32]) -> Self {
        Self {
            session_id,
            binding,
            metadata_digest,
        }
    }

    fn request(
        &self,
        request_id: u64,
        operation: u16,
        payload: Vec<u8>,
    ) -> Result<Operation, BrokerError> {
        make_operation_request(
            self.session_id,
            request_id,
            self.binding.clone(),
            self.metadata_digest,
            operation,
            payload,
        )
    }

    #[track_caller]
    fn canonical<T: NoritoSerialize>(
        &self,
        request_id: u64,
        operation: u16,
        value: &T,
        limit: usize,
        encode_context: &str,
    ) -> Result<Operation, BrokerError> {
        let payload = encode_canonical(value, limit).expect(encode_context);
        self.request(request_id, operation, payload)
    }

    fn dispatch(
        &self,
        state: &ServerState,
        request_id: u64,
        operation: u16,
        payload: Vec<u8>,
        build_context: &str,
    ) -> Result<ScrubbedBytes, BrokerError> {
        let request = self
            .request(request_id, operation, payload)
            .expect(build_context);
        validate_operation_request(&request)?;
        dispatch_server_operation(state, &request)
    }

    fn bind<'a>(
        state: &'a ServerState,
        session_id: [u8; 32],
        operation: u16,
        frame_limit: usize,
        label: &'static str,
    ) -> BoundOp<'a> {
        BoundOp {
            state,
            envelope: Self::for_state(state, session_id),
            operation,
            frame_limit,
            label,
        }
    }
}

impl BoundOp<'_> {
    #[track_caller]
    fn request<T: NoritoSerialize>(&self, request_id: u64, value: &T) -> Operation {
        self.envelope
            .canonical(
                request_id,
                self.operation,
                value,
                self.frame_limit,
                self.label,
            )
            .expect(self.label)
    }

    #[track_caller]
    fn raw_request(&self, request_id: u64, payload: Vec<u8>) -> Operation {
        self.envelope
            .request(request_id, self.operation, payload)
            .expect(self.label)
    }

    #[track_caller]
    fn validated_raw(&self, request_id: u64, payload: Vec<u8>) -> Operation {
        let request = self.raw_request(request_id, payload);
        accept_request(&request);
        request
    }

    #[track_caller]
    fn dispatch_raw(&self, request_id: u64, payload: Vec<u8>) -> (Operation, ScrubbedBytes) {
        let request = self.validated_raw(request_id, payload);
        let result = dispatch_server_operation(self.state, &request).expect(self.label);
        (request, result)
    }

    #[track_caller]
    fn validated<T: NoritoSerialize>(&self, request_id: u64, value: &T) -> Operation {
        let request = self.request(request_id, value);
        accept_request(&request);
        request
    }

    #[track_caller]
    fn dispatch<T: NoritoSerialize>(
        &self,
        request_id: u64,
        value: &T,
    ) -> (Operation, ScrubbedBytes) {
        let request = self.validated(request_id, value);
        let result = dispatch_server_operation(self.state, &request).expect(self.label);
        (request, result)
    }

    #[track_caller]
    fn assert_invalid<T: NoritoSerialize>(
        &self,
        request_id: u64,
        value: &T,
        expected: BrokerError,
    ) -> Operation {
        let request = self.request(request_id, value);
        assert_eq!(
            validate_operation_request(&request),
            Err(expected),
            "{}",
            self.label
        );
        request
    }

    #[track_caller]
    fn decode<T>(&self, result: &[u8]) -> T
    where
        T: NoritoSerialize,
        for<'de> T: NoritoDeserialize<'de>,
    {
        decode_canonical(result, self.frame_limit).expect(self.label)
    }
}

fn sign_exchange(
    operations: &OperationFixture,
    request_id: u64,
    payload: Vec<u8>,
) -> (Operation, OperationResponseV1) {
    let request = operations
        .canonical(
            request_id,
            OPERATION_SIGN_V1,
            &SignRequestWireV1 { payload },
            MAX_OPERATION_FRAME_BYTES_V1,
            "encode test signing request",
        )
        .expect("build test signing request");
    let result = encode_canonical(
        &SignResultWireV1 {
            signature: [0x44; 64],
        },
        MAX_OPERATION_FRAME_BYTES_V1,
    )
    .expect("encode test signing result");
    let response = operation_response(&request, STATUS_OK_V1, result);
    (request, response)
}

#[track_caller]
fn assert_known_operations(operations: &[u16], frame_limit: usize) {
    for &operation in operations {
        assert!(operation_is_known(operation), "operation {operation}");
        assert_eq!(
            operation_frame_limit(operation),
            frame_limit,
            "operation {operation}"
        );
    }
}

#[track_caller]
fn assert_binding_mismatch(binding: &Binding, backends: &Backends) {
    server_case(
        make_server_observation(binding, backends).err(),
        ServerError::BindingMismatch,
    );
}

#[track_caller]
fn assert_state_error(catalog: &Bindings, backends: Backends, expected: ServerError) {
    assert_eq!(
        prepare_server_state(catalog, backends).err(),
        Some(expected)
    );
}

fn prepared_state(catalog: &Bindings, backends: Backends) -> ServerState {
    prepare_server_state(catalog, backends).expect("prepare exact test provider state")
}

#[track_caller]
fn single_provider_state(
    chain_id: &str,
    binding: Binding,
    backends: Backends,
    qualification_context: &str,
) -> ServerState {
    let observation = make_server_observation(&binding, &backends).expect(qualification_context);
    ServerState {
        chain_id: chain_id.to_owned(),
        catalog: vec![binding],
        observations: vec![observation],
        backends,
    }
}

fn delivery_operation(
    state: &ServerState,
    request_id: u64,
    operation: u16,
    payload: Vec<u8>,
) -> Operation {
    OperationFixture::for_state(state, TEST_SESSION_ID)
        .request(request_id, operation, payload)
        .expect("build moderation delivery broker operation")
}

fn dispatch_test_operation(
    state: &ServerState,
    request_id: u64,
    operation: u16,
    payload: Vec<u8>,
) -> Result<ScrubbedBytes, BrokerError> {
    OperationFixture::for_state(state, TEST_SESSION_ID).dispatch(
        state,
        request_id,
        operation,
        payload,
        "build test broker operation",
    )
}

fn checkpoint_catalog() -> Bindings {
    qualified_catalog(
        Slot::GovernanceDagCheckpointStore,
        TEST_CHECKPOINT_HANDLE,
        7,
    )
}

fn moderation_catalog() -> Bindings {
    qualified_catalog(
        Slot::ModerationQuarantineKeyWrapper,
        TEST_MODERATION_HANDLE,
        7,
    )
}

fn project_single_binding(catalog: &Bindings) -> Binding {
    Binding::try_from_binding(catalog.iter().next().expect("one test binding"))
        .expect("project test binding")
}

fn retention_catalog() -> Bindings {
    qualified_catalog(
        Slot::ReputationFinalizedArchiveRetentionAuthority,
        TEST_REPUTATION_RETENTION_HANDLE,
        7,
    )
}

fn reputation_handle(slot: Slot) -> &'static str {
    match slot {
        Slot::ReputationJournalTransactionSubmitter => TEST_REPUTATION_JOURNAL_HANDLE,
        Slot::ReputationThresholdSigner => TEST_REPUTATION_THRESHOLD_HANDLE,
        Slot::ReputationGovernanceDag => TEST_REPUTATION_GOVERNANCE_HANDLE,
        Slot::ReputationJournalCheckpoint => TEST_REPUTATION_CHECKPOINT_HANDLE,
        _ => panic!("slot is not a reputation runtime provider"),
    }
}

fn reputation_catalog(slot: Slot) -> Bindings {
    qualified_catalog(
        slot,
        reputation_handle(slot),
        if slot == Slot::ReputationJournalCheckpoint {
            reputation::REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1
        } else {
            7
        },
    )
}

fn reputation_binding(slot: Slot) -> Binding {
    project_single_binding(&reputation_catalog(slot))
}

fn billing_handle(slot: Slot) -> &'static str {
    match slot {
        Slot::BillingFinalizedQuery => TEST_BILLING_QUERY_HANDLE,
        Slot::BillingJournalVerifier => TEST_BILLING_VERIFIER_HANDLE,
        Slot::BillingStatementSigner => TEST_BILLING_SIGNER_HANDLE,
        Slot::BillingStatementPublisher => TEST_BILLING_PUBLISHER_HANDLE,
        Slot::BillingAcknowledgementAuthority => TEST_BILLING_ACKNOWLEDGEMENT_HANDLE,
        Slot::BillingEpochWitnessStore => TEST_BILLING_EPOCH_STORE_HANDLE,
        _ => panic!("slot is not a hedging/billing runtime provider"),
    }
}

fn billing_binding(slot: Slot) -> Binding {
    let catalog = qualified_catalog(slot, billing_handle(slot), 7);
    project_single_binding(&catalog)
}

fn billing_operation_request(
    slot: Slot,
    request_id: u64,
    operation: u16,
    payload: Vec<u8>,
) -> Operation {
    OperationFixture::new(TEST_SESSION_ID, billing_binding(slot), [0xB1; 32])
        .request(request_id, operation, payload)
        .expect("build billing broker operation")
}

type BillingResult<T> = Result<T, billing::HedgingBillingExternalError>;

#[derive(Debug)]
struct BillingProvider {
    handle: &'static str,
    revision: u64,
}

impl BillingProvider {
    fn exact(slot: Slot) -> Self {
        Self {
            handle: billing_handle(slot),
            revision: 7,
        }
    }

    const fn substituted() -> Self {
        Self {
            handle: "runtime://sorafs/billing/substituted-primary",
            revision: 7,
        }
    }

    fn adapter_identity(&self) -> BillingResult<billing::HedgingBillingRuntimeAdapterIdentityV1> {
        Ok(billing::HedgingBillingRuntimeAdapterIdentityV1 {
            handle: self.handle.to_owned(),
        })
    }
}

impl billing::HedgingBillingRuntimeProviderV1 for BillingProvider {
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        billing::HedgingBillingRuntimeProviderQualificationV1,
        billing::HedgingBillingRuntimeProviderReadinessErrorV1,
    > {
        Ok(billing::HedgingBillingRuntimeProviderQualificationV1::new(
            self.revision,
            TEST_POLICY_DIGEST,
        ))
    }
}

impl billing::HedgingBillingFinalizedQuery for BillingProvider {
    fn identity(&self) -> BillingResult<billing::HedgingBillingRuntimeAdapterIdentityV1> {
        self.adapter_identity()
    }

    fn check_readiness(&self) -> BillingResult<()> {
        Ok(())
    }

    fn supplies_period_closes(&self) -> bool {
        true
    }

    fn finalized_head(&self) -> BillingResult<billing::HedgingBillingFinalizedCursorV1> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }

    fn query_finalized_page(
        &self,
        _position: billing::HedgingBillingQueryPositionV1,
        _max_events: u32,
    ) -> BillingResult<Option<billing::HedgingBillingFinalizedEventPageV1>> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }

    fn query_finalized_period_close(
        &self,
        _period_end_unix: u64,
        _position: billing::HedgingBillingQueryPositionV1,
    ) -> BillingResult<Option<billing::HedgingBillingFinalizedPeriodCloseV1>> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }
}

impl billing::HedgingBillingJournalVerifier for BillingProvider {
    fn identity(&self) -> BillingResult<billing::HedgingBillingRuntimeAdapterIdentityV1> {
        self.adapter_identity()
    }

    fn check_readiness(&self) -> BillingResult<()> {
        Ok(())
    }

    fn verify_page(
        &self,
        _chain_id: &model::ChainId,
        _previous: Option<billing::HedgingBillingJournalCommitmentV1>,
        _page: &billing::HedgingBillingFinalizedEventPageV1,
    ) -> BillingResult<()> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }

    fn verify_period_close(
        &self,
        _chain_id: &model::ChainId,
        _close: &billing::HedgingBillingFinalizedPeriodCloseV1,
    ) -> BillingResult<()> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }

    fn verify_epoch_transition(
        &self,
        _chain_id: &model::ChainId,
        _transition: &billing::HedgingBillingEpochTransitionV1,
    ) -> BillingResult<()> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }
}

impl billing::BillingStatementRuntimeSigner for BillingProvider {
    fn identity(&self) -> BillingResult<billing::BillingStatementSignerIdentityV1> {
        Ok(billing::BillingStatementSignerIdentityV1 {
            provider_handle: self.handle.to_owned(),
            signer_id: "billing-signer-primary".to_owned(),
            public_key: TEST_SIGNER_KEY,
        })
    }

    fn check_readiness(&self) -> BillingResult<()> {
        Ok(())
    }

    fn sign_digest(&self, _digest: [u8; 32]) -> BillingResult<[u8; 64]> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }
}

impl billing::BillingStatementPublisher for BillingProvider {
    fn identity(&self) -> BillingResult<billing::BillingStatementPublisherIdentityV1> {
        Ok(billing::BillingStatementPublisherIdentityV1 {
            provider_handle: self.handle.to_owned(),
            publisher_id: "billing-publisher-primary".to_owned(),
            route_id: "billing-publication-primary".to_owned(),
            public_key: TEST_SIGNER_KEY,
        })
    }

    fn check_readiness(&self) -> BillingResult<()> {
        Ok(())
    }

    fn publish(
        &self,
        _idempotency_key: [u8; 32],
        _signed_statement_digest: [u8; 32],
        _statement: &billing::SignedGovernedBillingStatementV1,
    ) -> BillingResult<billing::BillingStatementPublicationReceiptV1> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }

    fn lookup(
        &self,
        _statement_id: [u8; 32],
    ) -> BillingResult<Option<billing::BillingStatementAuthoritativePublicationV1>> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }
}

impl billing::BillingStatementAcknowledgementAuthority for BillingProvider {
    fn identity(
        &self,
    ) -> BillingResult<billing::BillingStatementAcknowledgementAuthorityIdentityV1> {
        Ok(
            billing::BillingStatementAcknowledgementAuthorityIdentityV1 {
                provider_handle: self.handle.to_owned(),
            },
        )
    }

    fn check_readiness(&self) -> BillingResult<()> {
        Ok(())
    }

    fn verify(
        &self,
        _statement: &billing::SignedGovernedBillingStatementV1,
        _acknowledgement: &billing::BillingStatementAcknowledgementV1,
    ) -> BillingResult<()> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }

    fn record(
        &self,
        _statement: &billing::SignedGovernedBillingStatementV1,
        _acknowledgement: &billing::BillingStatementAcknowledgementV1,
    ) -> BillingResult<billing::BillingStatementAcknowledgementV1> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }

    fn lookup(
        &self,
        _statement_id: [u8; 32],
    ) -> BillingResult<Option<billing::BillingStatementAcknowledgementV1>> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }
}

impl billing::HedgingBillingEpochWitnessStore for BillingProvider {
    fn check_readiness(&self) -> BillingResult<()> {
        Ok(())
    }

    fn load_latest(&self) -> BillingResult<Option<billing::HedgingBillingEpochWitnessRecordV1>> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }

    fn load_epoch(
        &self,
        _epoch_sequence: u64,
    ) -> BillingResult<Option<billing::HedgingBillingEpochWitnessRecordV1>> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }

    fn compare_and_swap_latest(
        &self,
        _expected_revision: Option<[u8; 32]>,
        _next: &billing::HedgingBillingEpochWitnessRecordV1,
    ) -> BillingResult<()> {
        Err(billing::HedgingBillingExternalError::Rejected)
    }
}

fn billing_backends(slot: Slot, substituted: bool) -> Backends {
    let provider = || {
        if substituted {
            Arc::new(BillingProvider::substituted())
        } else {
            Arc::new(BillingProvider::exact(slot))
        }
    };
    match slot {
        Slot::BillingFinalizedQuery => Backends::new().with_billing_finalized_query(provider()),
        Slot::BillingJournalVerifier => Backends::new().with_billing_journal_verifier(provider()),
        Slot::BillingStatementSigner => Backends::new().with_billing_statement_signer(provider()),
        Slot::BillingStatementPublisher => {
            Backends::new().with_billing_statement_publisher(provider())
        }
        Slot::BillingAcknowledgementAuthority => {
            Backends::new().with_billing_acknowledgement_authority(provider())
        }
        Slot::BillingEpochWitnessStore => {
            Backends::new().with_billing_epoch_witness_store(provider())
        }
        _ => panic!("slot is not a hedging/billing runtime provider"),
    }
}

fn reputation_backends(slot: Slot, substituted: bool) -> Backends {
    match slot {
        Slot::ReputationJournalTransactionSubmitter => Backends::new()
            .with_reputation_journal_transaction_submitter(Arc::new(if substituted {
                ReputationProvider::at("queue://sorafs/reputation/journal-substitute", false)
            } else {
                ReputationProvider::journal(false)
            })),
        Slot::ReputationThresholdSigner => {
            Backends::new().with_reputation_threshold_signer(Arc::new(if substituted {
                ReputationProvider::at("hsm://sorafs/reputation/threshold-substitute", false)
            } else {
                ReputationProvider::threshold(false)
            }))
        }
        Slot::ReputationGovernanceDag => {
            Backends::new().with_reputation_governance_dag(Arc::new(if substituted {
                ReputationProvider::at("dag://sorafs/reputation/publication-substitute", false)
            } else {
                ReputationProvider::governance(false)
            }))
        }
        Slot::ReputationJournalCheckpoint => {
            Backends::new().with_reputation_journal_checkpoint(Arc::new(if substituted {
                ReputationProvider::checkpoint("sealed://sorafs/reputation/checkpoint-substitute")
            } else {
                ReputationProvider::checkpoint(TEST_REPUTATION_CHECKPOINT_HANDLE)
            }))
        }
        _ => panic!("slot is not a reputation runtime provider"),
    }
}

fn reconciler_state(slot: Slot, provider: Arc<ReputationProvider>) -> ServerState {
    let backends = match slot {
        Slot::ReputationThresholdSigner => {
            Backends::new().with_reputation_threshold_signer(provider)
        }
        Slot::ReputationGovernanceDag => Backends::new().with_reputation_governance_dag(provider),
        _ => panic!("slot is not a reputation reconciliation provider"),
    };
    prepared_state(&reputation_catalog(slot), backends)
}

#[track_caller]
fn assert_reconcile_retries(
    operation: &BoundOp<'_>,
    payload: &[u8],
    backend: &ReputationProvider,
    idempotency_key: [u8; 32],
    label: &str,
) {
    let pending = ReputationReconcileResultWireV1 {
        outcome: 0,
        canonical_result: Vec::new(),
        failure_receipt: [0; 32],
    };
    for request_id in [1, 2] {
        let (request, result) = operation.dispatch_raw(request_id, payload.to_vec());
        accept_result(&request, STATUS_OK_V1, &result);
        assert_eq!(
            operation.decode::<ReputationReconcileResultWireV1>(&result),
            pending
        );
    }
    assert_eq!(
        backend.reconciled_keys.lock().expect(label).as_slice(),
        &[idempotency_key, idempotency_key],
        "{label} retries preserve the exact operation key"
    );
}

macro_rules! impl_reputation_provider_probe {
    ($provider:ty) => {
        impl reputation::ReputationRuntimeProviderV1 for $provider {
            fn handle(&self) -> &str {
                self.handle
            }

            fn qualification(
                &self,
            ) -> Result<
                reputation::ReputationRuntimeProviderQualificationV1,
                reputation::ReputationExternalFailureV1,
            > {
                Ok(reputation::ReputationRuntimeProviderQualificationV1::new(
                    self.revision.load(Ordering::SeqCst),
                    TEST_POLICY_DIGEST,
                ))
            }
        }
    };
}

#[derive(Debug)]
struct ReputationProvider {
    handle: &'static str,
    revision: AtomicU64,
    drift_after_operation: bool,
    submit_calls: AtomicU64,
    reconciled_keys: Mutex<Vec<[u8; 32]>>,
}

impl ReputationProvider {
    fn at(handle: &'static str, drift_after_operation: bool) -> Self {
        Self {
            handle,
            revision: AtomicU64::new(7),
            drift_after_operation,
            submit_calls: AtomicU64::new(0),
            reconciled_keys: Mutex::new(Vec::new()),
        }
    }

    fn journal(drift: bool) -> Self {
        Self::at(TEST_REPUTATION_JOURNAL_HANDLE, drift)
    }

    fn threshold(drift: bool) -> Self {
        Self::at(TEST_REPUTATION_THRESHOLD_HANDLE, drift)
    }

    fn governance(drift: bool) -> Self {
        Self::at(TEST_REPUTATION_GOVERNANCE_HANDLE, drift)
    }

    fn checkpoint(handle: &'static str) -> Self {
        let provider = Self::at(handle, false);
        provider.revision.store(
            reputation::REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1,
            Ordering::SeqCst,
        );
        provider
    }

    fn finish_operation(&self) {
        if self.drift_after_operation {
            self.revision.store(8, Ordering::SeqCst);
        }
    }

    fn record_key(&self, key: [u8; 32], context: &str) {
        self.reconciled_keys.lock().expect(context).push(key);
        if self.drift_after_operation {
            self.revision.store(8, Ordering::SeqCst);
        }
    }
}

impl_reputation_provider_probe!(ReputationProvider);

impl reputation::ReputationJournalTransactionSubmitterV1 for ReputationProvider {
    fn supports_authority(&self, _authority: &AccountId) -> bool {
        self.finish_operation();
        true
    }

    fn submit(
        &self,
        _request: &reputation::ReputationJournalTransactionRequestV1,
    ) -> reputation::ReputationJournalTransactionSubmitOutcomeV1 {
        self.submit_calls.fetch_add(1, Ordering::SeqCst);
        self.finish_operation();
        reputation::ReputationJournalTransactionSubmitOutcomeV1::Queued {
            receipt: [0x81; 32],
        }
    }
}

impl reputation::ReputationThresholdSignerClientV1 for ReputationProvider {
    fn reconcile_signature(
        &self,
        request: &reputation::ReputationThresholdSigningRequestV1,
    ) -> Result<
        Option<manifest::reputation::signed::SignedReputationSnapshotV1>,
        reputation::ReputationExternalFailureV1,
    > {
        self.record_key(request.idempotency_key, "threshold reconciled-key lock");
        Ok(None)
    }
}

impl reputation::ReputationGovernanceDagClientV1 for ReputationProvider {
    fn reconcile_publication(
        &self,
        request: &reputation::ReputationGovernanceDagPublicationRequestV1,
    ) -> Result<
        Option<reputation::ReputationGovernanceDagReadbackV1>,
        reputation::ReputationExternalFailureV1,
    > {
        self.record_key(request.idempotency_key, "governance reconciled-key lock");
        Ok(None)
    }
}

impl reputation::ReputationJournalCheckpointRuntimeV1 for ReputationProvider {
    fn load_latest(
        &self,
    ) -> Result<
        Option<reputation::ReputationJournalSealedCheckpointRecordV1>,
        reputation::ReputationJournalCheckpointExternalErrorV1,
    > {
        Ok(None)
    }

    fn compare_and_swap_latest(
        &self,
        _expected_revision: Option<[u8; 32]>,
        _next: &reputation::ReputationJournalSealedCheckpointRecordV1,
    ) -> Result<(), reputation::ReputationJournalCheckpointExternalErrorV1> {
        Err(reputation::ReputationJournalCheckpointExternalErrorV1::Rejected)
    }
}

fn reputation_snapshot() -> manifest::reputation::signed::SignedReputationSnapshotV1 {
    let scoring_evidence = manifest::reputation::signed::ReputationScoringEvidenceV1 {
        version: manifest::reputation::signed::REPUTATION_SCORING_EVIDENCE_VERSION_V1,
        provider_inputs: vec![manifest::reputation::ReputationProviderInputV1 {
            version: manifest::reputation::REPUTATION_PROVIDER_INPUT_VERSION_V1,
            provider_id: "provider-a".to_owned(),
            metrics: manifest::reputation::ReputationProviderMetricsV1 {
                version: manifest::reputation::REPUTATION_PROVIDER_METRICS_VERSION_V1,
                por_success_bps: 9_800,
                pdp_success_bps: 9_700,
                potr_success_bps: 9_600,
                latency_health_bps: 9_500,
                dispute_rate_bps: 0,
                token_violation_rate_bps: 0,
                repair_breach_rate_bps: 0,
            },
            reserve_stage: manifest::reputation::ReputationReserveStageV1::Active,
            previous_score_bps: None,
            active_dispute: false,
            slashing_event: false,
        }],
        trust_edges: Vec::new(),
    };
    let snapshot = manifest::reputation::build_reputation_snapshot(
        [0x91; 16],
        1_700_000_000,
        manifest::reputation::ReputationWeightsV1::default(),
        &scoring_evidence.provider_inputs,
        None,
    )
    .expect("build reputation broker snapshot");
    let scoring_evidence_digest = scoring_evidence
        .canonical_digest()
        .expect("digest reputation broker evidence");
    let policy_digest = [0x92; 32];
    let signing_digest = manifest::reputation::signed::snapshot_signing_digest(
        &snapshot,
        policy_digest,
        scoring_evidence_digest,
    )
    .expect("digest reputation broker snapshot");
    let keypair = ed25519_keypair(0x93);
    let signature = iroha_crypto::Signature::new(keypair.private_key(), &signing_digest);
    let signature: [u8; 64] = signature
        .payload()
        .try_into()
        .expect("Ed25519 signature length");
    manifest::reputation::signed::SignedReputationSnapshotV1 {
        version: manifest::reputation::signed::SIGNED_REPUTATION_SNAPSHOT_VERSION_V1,
        policy_digest,
        snapshot,
        scoring_evidence_digest,
        scoring_evidence,
        signatures: vec![
            manifest::reputation::signed::ReputationSnapshotSignatureV1 {
                signer_id: "threshold-a".to_owned(),
                signature,
            },
        ],
    }
}

fn make_threshold_request() -> reputation::ReputationThresholdSigningRequestV1 {
    let signed = reputation_snapshot();
    let snapshot_signing_digest = signed
        .signing_digest()
        .expect("digest signed reputation snapshot");
    let target_finalized = node::reputation::ReputationFinalizedIdentityV1 {
        height: 10,
        block_hash: [0x94; 32],
    };
    let material = node::reputation::ReputationUnsignedSigningMaterialV1 {
        version: node::reputation::REPUTATION_UNSIGNED_MATERIAL_VERSION_V1,
        chain_id: model::ChainId::from("server-test-chain"),
        ingest_policy_digest: [0x95; 32],
        snapshot_trust_policy_digest: signed.policy_digest,
        window_start_height: 1,
        window_end_height: target_finalized.height,
        target_finalized,
        target_finalized_at_unix_ms: 1_700_000_000_000,
        source_finality: vec![node::reputation::ReputationSourceFinalityV1 {
            source: node::reputation::ReputationSourceV1::Proof,
            observed_through: target_finalized,
            last_event: None,
        }],
        scoring_evidence: signed.scoring_evidence.clone(),
        scoring_evidence_digest: signed.scoring_evidence_digest,
        snapshot: signed.snapshot,
        snapshot_signing_digest,
    };
    let material_digest = reputation_hash_canonical(
        b"sorafs-reputation-unsigned-material-delivery-v1",
        &material,
    )
    .expect("digest reputation threshold material");
    let idempotency_key = reputation_publication_idempotency_key(
        b"sorafs-reputation-threshold-signing-operation-v1",
        1,
        material_digest,
        None,
    )
    .expect("derive reputation threshold idempotency key");
    reputation::ReputationThresholdSigningRequestV1 {
        sequence: 1,
        material_digest,
        idempotency_key,
        material,
    }
}

fn make_governance_request() -> reputation::ReputationGovernanceDagPublicationRequestV1 {
    let signed_result = reputation_snapshot();
    let canonical_signed_result = signed_result
        .canonical_bytes()
        .expect("encode signed reputation snapshot");
    let signed_result_digest = reputation_signed_result_digest(&canonical_signed_result)
        .expect("digest signed reputation result");
    let material_digest = [0x96; 32];
    let idempotency_key = reputation_publication_idempotency_key(
        b"sorafs-reputation-governance-publication-operation-v1",
        1,
        material_digest,
        Some(signed_result_digest),
    )
    .expect("derive reputation Governance DAG idempotency key");
    reputation::ReputationGovernanceDagPublicationRequestV1 {
        sequence: 1,
        material_digest,
        signed_result_digest,
        idempotency_key,
        signed_result,
        canonical_signed_result,
    }
}

fn signer_backends() -> Backends {
    Backends::new().with_governance_dag_signer(Arc::new(ScriptedReadySigner::stable()))
}

fn request_auth_backends() -> Backends {
    Backends::new().with_governance_dag_ipfs_authenticator(Arc::new(RequestAuthenticator::exact()))
}

fn proof_signer_state(signer: Arc<dyn torii::SoraFsProofOutcomeTransactionSigner>) -> ServerState {
    prepared_state(
        &proof_signer_catalog(),
        Backends::new().with_proof_outcome_transaction_signer(signer),
    )
}

fn request_auth_state() -> ServerState {
    prepared_state(&request_auth_catalog(), request_auth_backends())
}

fn request_auth_request(
    scope: node::GovernanceDagAuthenticationScope,
) -> node::GovernanceDagCanonicalRequestV1 {
    node::GovernanceDagCanonicalRequestV1::try_new(
        scope,
        "POST",
        "https://kubo.example/api/v0/dag/put?pin=true",
        vec![
            node::GovernanceDagCanonicalRequestHeaderV1::try_new(
                "content-type",
                "application/vnd.ipld.car",
            )
            .expect("canonical request-auth header"),
        ],
        4,
        *blake3::hash(b"body").as_bytes(),
        1024,
    )
    .expect("canonical request-auth descriptor")
}

fn checkpoint_state(store: Arc<dyn node::GovernanceDagSealedCheckpointStore>) -> ServerState {
    prepared_state(
        &checkpoint_catalog(),
        Backends::new().with_governance_dag_checkpoint_store(store),
    )
}

fn moderation_state(key_wrapper: Arc<dyn node::ModerationQuarantineKeyWrapper>) -> ServerState {
    prepared_state(
        &moderation_catalog(),
        Backends::new().with_moderation_quarantine_key_wrapper(key_wrapper),
    )
}

struct CheckpointOperations<'a>(&'a ServerState);

impl CheckpointOperations<'_> {
    fn compare_and_swap(
        &self,
        request_id: u64,
        slot: node::GovernanceDagSealedStateSlot,
        expected_revision: Option<[u8; 32]>,
        next: &node::GovernanceDagSealedStateRecord,
    ) -> Result<ScrubbedBytes, BrokerError> {
        dispatch_test_operation(
            self.0,
            request_id,
            OPERATION_SEALED_COMPARE_AND_SWAP_V1,
            sealed_compare_payload(slot, expected_revision, next),
        )
    }

    fn delete(
        &self,
        request_id: u64,
        slot: node::GovernanceDagSealedStateSlot,
        expected_revision: [u8; 32],
    ) -> Result<ScrubbedBytes, BrokerError> {
        dispatch_test_operation(
            self.0,
            request_id,
            OPERATION_SEALED_DELETE_V1,
            sealed_delete_payload(slot, expected_revision),
        )
    }

    fn load(
        &self,
        request_id: u64,
        slot: node::GovernanceDagSealedStateSlot,
    ) -> Result<ScrubbedBytes, BrokerError> {
        dispatch_test_operation(
            self.0,
            request_id,
            OPERATION_SEALED_LOAD_V1,
            encode_canonical(
                &SealedLoadRequestWireV1 {
                    slot: sealed_slot_to_wire(slot),
                },
                MAX_OPERATION_FRAME_BYTES_V1,
            )
            .expect("encode sealed load"),
        )
    }
}

const MODERATION_TEST_CONTEXT_DIGEST: [u8; 32] = [0x31; 32];
const MODERATION_TEST_DEK: [u8; 32] = [0x52; 32];

const fn wrap_request() -> ModerationQuarantineWrapDekRequestWireV1 {
    ModerationQuarantineWrapDekRequestWireV1 {
        context_digest: MODERATION_TEST_CONTEXT_DIGEST,
        dek: MODERATION_TEST_DEK,
    }
}

fn unwrap_request(wrapped_dek: Vec<u8>) -> ModerationQuarantineUnwrapDekRequestWireV1 {
    ModerationQuarantineUnwrapDekRequestWireV1 {
        key_id: TEST_MODERATION_KEY_ID.to_owned(),
        context_digest: MODERATION_TEST_CONTEXT_DIGEST,
        wrapped_dek,
    }
}

fn wrap_payload() -> Vec<u8> {
    encode_canonical(&wrap_request(), MOD_BYTES).expect("encode moderation wrap request")
}

fn sealed_compare_payload(
    slot: node::GovernanceDagSealedStateSlot,
    expected_revision: Option<[u8; 32]>,
    next: &node::GovernanceDagSealedStateRecord,
) -> Vec<u8> {
    encode_canonical(
        &SealedCompareAndSwapRequestWireV1 {
            slot: sealed_slot_to_wire(slot),
            expected_revision,
            next: SealedRecordWireV1 {
                generation: next.generation,
                revision: next.revision,
                payload: next.payload.clone(),
            },
        },
        MAX_OPERATION_FRAME_BYTES_V1,
    )
    .expect("encode sealed compare-and-swap request")
}

fn sealed_delete_payload(
    slot: node::GovernanceDagSealedStateSlot,
    expected_revision: [u8; 32],
) -> Vec<u8> {
    encode_canonical(
        &SealedDeleteRequestWireV1 {
            slot: sealed_slot_to_wire(slot),
            expected_revision,
        },
        MAX_OPERATION_FRAME_BYTES_V1,
    )
    .expect("encode sealed delete request")
}

fn provider_binding(slot: Slot, handle: &str, revision: u64, policy_digest: [u8; 32]) -> Binding {
    let catalog = Bindings::qualified_for_test("test-chain", slot, handle, revision, policy_digest);
    project_single_binding(&catalog)
}

fn provider_ingest_signer_binding() -> ProviderIngestSignerBindingWireV1 {
    ProviderIngestSignerBindingWireV1 {
        runtime_handle: "pkcs11://sorafs/provider-ingest/signer-primary".to_owned(),
        adapter_revision: 3,
        signer_policy_id: [0xA1; 32],
        signer_policy_revision: 1,
        signer_policy_predecessor_digest: None,
        signer_policy_digest: [0xA2; 32],
        algorithm: 1,
        public_key: TEST_SIGNER_KEY.to_vec(),
    }
}

fn assert_exact_runtime(binding: &Binding, backends: &Backends, qualification_label: &str) {
    accept_binding(binding);
    accept_observation(binding, &observation(binding));
    validate_exact_backend_set(std::slice::from_ref(binding), backends)
        .expect("accept exact backend set");
    make_server_observation(binding, backends).expect(qualification_label);
    server_case(
        validate_exact_backend_set(&[], backends).err(),
        ServerError::BackendSetMismatch,
    );
    server_case(
        validate_exact_backend_set(std::slice::from_ref(binding), &Backends::new()).err(),
        ServerError::BackendSetMismatch,
    );
}

fn assert_auth_confusion(binding: &Binding) {
    let mut confused = binding.clone();
    confused.governance_request_auth_public_key = Some(TEST_SIGNER_KEY);
    confused.governance_request_auth_max_body_bytes = Some(1_024);
    binding_err((validate_wire_binding(&confused)).err());
}

fn signer_binding() -> Binding {
    provider_binding(
        Slot::GovernanceDagSigner,
        "hsm://governance/producer-primary",
        7,
        TEST_POLICY_DIGEST,
    )
}

fn stream_token_signer_binding() -> Binding {
    let mut binding = signer_binding();
    binding.slot = Slot::StreamTokenSigner.wire_id();
    binding.handle = "pkcs11:prod/sorafs/stream-token/primary".to_owned();
    binding.stream_token_signer_public_key = Some(TEST_SIGNER_KEY);
    binding
}

fn plain_runtime_binding(slot: Slot, handle: &str) -> Binding {
    let mut binding = signer_binding();
    binding.slot = slot.wire_id();
    binding.handle = handle.to_owned();
    binding
}

fn appeal_signer_state(signer: Arc<AppealSigner>) -> ServerState {
    let public_key = signer.keypair().public_key().clone();
    let authority = AccountId::new(public_key.clone());
    let mut binding = plain_runtime_binding(
        Slot::AppealFinanceTransactionSigner,
        TEST_APPEAL_FINANCE_SIGNER_HANDLE,
    );
    binding.appeal_finance_signer_binding = Some(AppealFinanceSignerBindingWireV1 {
        authority,
        public_key,
        valid_from_block_height: 1,
        revoked_at_block_height: None,
    });
    accept_binding(&binding);
    single_provider_state(
        "server-test-chain",
        binding,
        Backends::new().with_appeal_finance_transaction_signer(signer),
        "observe exact appeal-finance transaction signer",
    )
}

fn pop_binding() -> Binding {
    let mut binding = plain_runtime_binding(Slot::PopCredentialProviderRegistry, TEST_POP_HANDLE);
    binding.pop_credential_runtime_binding = Some(PopCredentialRuntimeBindingWireV1 {
        issuer_policy_digest: [0x81; 32],
        issuer_id: "pop-issuer-production-primary".to_owned(),
        issuer_hsm_key_id: "pkcs11:pop/issuer:primary".to_owned(),
        issuer_public_key: request_auth_public_key(),
        enrollment_recipient_key_id: "kms:pop/enrollment:primary".to_owned(),
        enrollment_recipient_public_key_digest: [0x82; 32],
        wallet_wrapping_key_id: "kms:pop/wallet:primary".to_owned(),
    });
    binding
}

fn por_archive_binding() -> Binding {
    let mut binding =
        plain_runtime_binding(Slot::PorFinalizedReplayArchive, TEST_POR_ARCHIVE_HANDLE);
    binding.por_replay_archive_binding = Some(
        node::PorFinalizedReplayArchiveBindingV1::try_new(
            [0xB7; 32],
            7,
            TEST_POLICY_DIGEST,
            request_auth_public_key(),
        )
        .expect("valid replay-archive test binding"),
    );
    binding.por_replay_archive_proof_limits = Some(PorReplayArchiveProofLimitsWireV1 {
        max_successor_receipts: 1_024,
        max_successor_proof_bytes: 1_048_576,
    });
    binding
}

fn test_signature(payload: &[u8]) -> [u8; 64] {
    let signature = iroha_crypto::Signature::try_new(request_auth_keypair().private_key(), payload)
        .expect("sign replay-archive test payload");
    signature
        .payload()
        .try_into()
        .expect("Ed25519 signatures are exactly 64 bytes")
}

fn por_replay_archive_record_fixture() -> node::PorFinalizedReplayArchiveRecordV1 {
    use manifest::{
        por::{
            AUDIT_VERDICT_VERSION_V1, AuditOutcomeV1, AuditVerdictV1, POR_CHALLENGE_VERSION_V1,
            PorChallengeV1, derive_challenge_id, derive_challenge_seed,
        },
        provider_advert::{AdvertSignature, SignatureAlgorithm},
    };
    use model::sorafs::reputation::{PorTerminalOutcomeV1, PorTerminalStatusV1};

    const ISSUED_AT: u64 = 1_700_000_000;
    const SUBMITTED_AT: u64 = 1_700_000_100;
    const DECIDED_AT: u64 = 1_700_000_300;
    const DEADLINE_AT: u64 = 1_700_000_600;

    let manifest_digest = [0x22; 32];
    let provider_id = [0x33; 32];
    let epoch_id = 123;
    let drand_round = 456;
    let drand_randomness = [0x41; 32];
    let seed = derive_challenge_seed(&drand_randomness, None, &manifest_digest, epoch_id);
    let challenge_id =
        derive_challenge_id(&seed, &manifest_digest, &provider_id, epoch_id, drand_round);
    let challenge = PorChallengeV1 {
        version: POR_CHALLENGE_VERSION_V1,
        challenge_id,
        manifest_digest,
        provider_id,
        epoch_id,
        drand_round,
        drand_randomness,
        drand_signature: [0x61; 48],
        vrf_output: None,
        vrf_proof: None,
        forced: true,
        chunking_profile: "sorafs.sf1@1.0.0".to_owned(),
        seed,
        sample_tier: 1,
        sample_count: 1,
        sample_indices: vec![0],
        issued_at: ISSUED_AT,
        deadline_at: DEADLINE_AT,
    };
    challenge
        .validate()
        .expect("valid replay-archive challenge");

    let proof_digest = [0x52; 32];
    let mut verdict = AuditVerdictV1 {
        version: AUDIT_VERDICT_VERSION_V1,
        manifest_digest,
        provider_id,
        challenge_id,
        proof_digest: Some(proof_digest),
        outcome: AuditOutcomeV1::Success,
        failure_reason: None,
        decided_at: DECIDED_AT,
        auditor_signatures: vec![AdvertSignature {
            algorithm: SignatureAlgorithm::Ed25519,
            public_key: Vec::new(),
            signature: Vec::new(),
        }],
        metadata: Vec::new(),
    };
    let auditor = ed25519_keypair(0x13);
    let verdict_payload = verdict
        .signature_payload_bytes()
        .expect("encode replay-archive verdict signature payload");
    verdict.auditor_signatures[0].public_key = auditor.public_key().to_bytes().1.to_vec();
    verdict.auditor_signatures[0].signature =
        iroha_crypto::Signature::try_new(auditor.private_key(), &verdict_payload)
            .expect("sign replay-archive verdict")
            .payload()
            .to_vec();
    verdict.validate().expect("valid replay-archive verdict");
    verdict
        .verify_signatures()
        .expect("authenticated replay-archive verdict");

    let fixture = PorArchiveRecord {
        finalized: PorFinalizedState {
            state: PorChallengeState {
                challenge,
                proof_digest: Some(proof_digest),
                proof_submitted_at: Some(SUBMITTED_AT),
            },
            verdict,
            stats: node::PorVerdictStats {
                success_samples: 1,
                failed_samples: 0,
            },
            repair_task_id: None,
            reputation_sequence: 1,
            reputation_terminal: PorTerminalOutcomeV1 {
                challenge_id,
                manifest_digest,
                epoch_id,
                drand_round,
                forced: true,
                sample_count: 1,
                failed_samples: 0,
                issued_at_unix_ms: ISSUED_AT * 1_000,
                deadline_at_unix_ms: DEADLINE_AT * 1_000,
                responded_at_unix_ms: Some(SUBMITTED_AT * 1_000),
                decided_at_unix_ms: DECIDED_AT * 1_000,
                proof_digest: Some(proof_digest),
                repair_task_id: None,
                verifier_latency_ms: Some(
                    u32::try_from((DECIDED_AT - SUBMITTED_AT) * 1_000)
                        .expect("test verifier latency fits u32"),
                ),
                status: PorTerminalStatusV1::Verified,
            },
        },
    };
    let canonical = encode_canonical(&fixture, MAX_POR_REPLAY_ARCHIVE_RECORD_BYTES_V1)
        .expect("encode replay-archive record fixture");
    decode_por_replay_archive_record(&canonical)
        .expect("fixture is the canonical production record layout")
}

fn privacy_prf_binding() -> Binding {
    plain_runtime_binding(Slot::PrivacyCyclePrfProvider, TEST_PRIVACY_PRF_HANDLE)
}

fn release_anchor_binding() -> Binding {
    plain_runtime_binding(
        Slot::PrivacyReleaseAnchor,
        TEST_PRIVACY_RELEASE_ANCHOR_HANDLE,
    )
}

fn leader_lease_binding() -> Binding {
    plain_runtime_binding(
        Slot::TransparencyLeaderLease,
        TEST_TRANSPARENCY_LEADER_LEASE_HANDLE,
    )
}

fn privacy_publisher_binding() -> Binding {
    plain_runtime_binding(
        Slot::FencedPrivacyPublisher,
        TEST_FENCED_PRIVACY_PUBLISHER_HANDLE,
    )
}

fn privacy_reader_binding() -> Binding {
    plain_runtime_binding(
        Slot::FencedPrivacyHeadReader,
        TEST_FENCED_PRIVACY_PUBLISHER_HANDLE,
    )
}

fn sample_fenced_privacy_head_evidence() -> (
    node::FencedTransparencyTargetHeadV1,
    node::FencedTransparencyPublicationInclusionV1,
) {
    let head = node::FencedTransparencyTargetHeadV1::try_new(3, [0x6B; 32], 2)
        .expect("canonical fenced privacy target head");
    let publication =
        node::FencedTransparencyPublicationInclusionV1::try_new([0x6C; 32], [0x6D; 32], head)
            .expect("canonical fenced privacy publication inclusion");
    (head, publication)
}

fn sample_fenced_privacy_request() -> node::FencedPrivacyPublicationRequestV1 {
    let query_id = [0x51; 32];
    let cycle_start_unix = 1_000;
    let cycle_end_unix = 2_000;
    let cycle_id = node::privacy_aggregate_cycle_id(query_id, cycle_start_unix, cycle_end_unix);
    let aggregate = manifest::ModerationPrivacyAggregateV1 {
        version: manifest::MODERATION_PRIVACY_AGGREGATE_VERSION_V1,
        aggregate_id: "sfm4c-runtime-broker-fenced-publication".to_owned(),
        window_start_unix: cycle_start_unix,
        window_end_unix: cycle_end_unix,
        generated_at_unix: cycle_end_unix,
        population_label: "runtime-broker-population".to_owned(),
        population_digest: [0x52; 32],
        privacy: manifest::ModerationPrivacyParametersV1 {
            version: manifest::MODERATION_PRIVACY_PARAMETERS_VERSION_V1,
            mode: manifest::ModerationPrivacyModeV1::DifferentialPrivacyWithSuppression,
            epsilon_numerator: Some(4),
            epsilon_denominator: Some(5),
            delta_ppb: Some(0),
            per_subject_metric_cap: Some(1),
            suppression_threshold: Some(25),
        },
        noise_source: manifest::ModerationPrivacyNoiseSourceV1::ThresholdPrf(
            manifest::ModerationPrivacyThresholdPrfCommitmentV1 {
                commitment: [0x53; 32],
            },
        ),
        metrics: vec![manifest::ModerationPrivacyAggregateMetricV1 {
            key: "moderation_actions".to_owned(),
            value: 7,
            unit: "count".to_owned(),
        }],
        policy_digest: [0x54; 32],
        metadata: vec![manifest::ModerationLedgerMetadataV1 {
            key: "publisher".to_owned(),
            value: "runtime-broker".to_owned(),
        }],
    };
    let publication = manifest::ModerationLedgerCyclePublicationV1 {
        version: manifest::MODERATION_LEDGER_PUBLICATION_VERSION_V1,
        block: manifest::ModerationLedgerBlockV1 {
            version: manifest::MODERATION_LEDGER_BLOCK_VERSION_V1,
            cycle_id,
            cycle_start_unix,
            cycle_end_unix,
            generated_at_unix: cycle_end_unix,
            entry_count: 0,
            entry_root: [0x55; 32],
            previous_block_hash: None,
        },
        proofs: Vec::new(),
        privacy_aggregates: vec![aggregate],
    };
    let canonical_payload = norito::to_bytes(&publication).expect("encode fenced publication");
    let payload_digest = *blake3::hash(&canonical_payload).as_bytes();
    let scope = node::TransparencyLeaderLeaseScopeV1::try_new(
        query_id,
        node::PrivacyAggregateCycleWindow {
            cycle_start_unix,
            cycle_end_unix,
            due_at_unix: cycle_end_unix,
        },
        [0x56; 32],
    )
    .expect("canonical fenced-publication lease scope");
    let lease_binding = node::TransparencyRuntimeProviderBindingV1::try_new(
        "sealed-cas://sorafs/transparency/leader-primary",
        9,
        [0x57; 32],
    )
    .expect("canonical fenced-publication lease binding");
    let lease = node::TransparencyLeaderLeaseGrantV1::try_new(
        [0x58; 32],
        scope,
        1,
        cycle_end_unix,
        cycle_end_unix + 1_000,
        lease_binding,
    )
    .expect("canonical fenced-publication leader lease");
    let anchor = node::PrivacyReleaseAnchorHeadV1::try_from_parts(
        query_id,
        1,
        cycle_id,
        [0x59; 32],
        Some([0x5A; 32]),
    )
    .expect("canonical fenced-publication anchor");
    let authorization = node::PrivacyPublicationAuthorizationV1::try_from_runtime_parts(
        lease,
        anchor,
        1,
        [0x59; 32],
        payload_digest,
    )
    .expect("canonical fenced-publication authorization");
    node::FencedPrivacyPublicationRequestV1::try_new(
        authorization,
        &publication,
        canonical_payload,
        None,
        0,
    )
    .expect("canonical fenced publication request")
}

fn checkpoint_binding() -> Binding {
    provider_binding(
        Slot::GovernanceDagCheckpointStore,
        "kms://governance/checkpoint-primary",
        7,
        TEST_POLICY_DIGEST,
    )
}

fn moderation_binding() -> Binding {
    provider_binding(
        Slot::ModerationQuarantineKeyWrapper,
        TEST_MODERATION_HANDLE,
        7,
        TEST_POLICY_DIGEST,
    )
}

fn evidence_viewer_binding(slot: Slot) -> Binding {
    let mut binding = provider_binding(
        slot,
        &format!("hsm://sorafs/evidence-viewer/slot-{}", slot.wire_id()),
        7,
        TEST_POLICY_DIGEST,
    );
    match slot {
        Slot::EvidenceViewerWebAuthn => {
            binding.evidence_viewer_webauthn_binding = Some(EvidenceViewerWebAuthnBindingWireV1 {
                rp_id: "review.example".to_owned(),
                allowed_origins: vec!["https://review.example".to_owned()],
                challenge_ttl_ms: 60_000,
            });
        }
        Slot::EvidenceViewerGrantAuthority => {
            binding.evidence_viewer_grant_ttl_ms = Some(300_000);
        }
        Slot::EvidenceViewerReceiptSigner => {
            binding.evidence_viewer_receipt_signer_public_key = Some(TEST_SIGNER_KEY);
        }
        Slot::EvidenceViewerCheckpointStore => {
            binding.evidence_viewer_checkpoint_max_bytes = Some(64 * 1024 * 1024);
        }
        Slot::EvidenceViewerCompactionArchive => {
            binding.evidence_viewer_archive_id = Some([0xC7; 32]);
            binding.evidence_viewer_archive_public_key = Some(TEST_SIGNER_KEY);
            binding.evidence_viewer_archive_max_bytes = Some(64 * 1024 * 1024 + 16 * 1024);
        }
        Slot::EvidenceViewerTransparencyPublisher => {
            binding.evidence_viewer_transparency_publisher_public_key = Some(TEST_SIGNER_KEY);
        }
        Slot::EvidenceViewerErasure => {}
        _ => panic!("not an evidence-viewer slot"),
    }
    binding
}

fn observation(binding: &Binding) -> ProviderObservationWireV1 {
    let signer_metadata = if binding.slot == Slot::GovernanceDagSigner.wire_id() {
        Some(SignerMetadataWireV1 {
            publisher_peer_id: b"12D3KooWRuntimeBrokerPrimary".to_vec(),
            public_key: TEST_SIGNER_KEY,
        })
    } else {
        None
    };
    let moderation_quarantine_active_key_id = (binding.slot
        == Slot::ModerationQuarantineKeyWrapper.wire_id())
    .then(|| TEST_MODERATION_KEY_ID.to_owned());
    let evidence_viewer_receipt_signer_public_key =
        if binding.slot == Slot::EvidenceViewerReceiptSigner.wire_id() {
            binding.evidence_viewer_receipt_signer_public_key
        } else {
            None
        };
    let evidence_viewer_archive_id =
        if binding.slot == Slot::EvidenceViewerCompactionArchive.wire_id() {
            binding.evidence_viewer_archive_id
        } else {
            None
        };
    let evidence_viewer_archive_public_key =
        if binding.slot == Slot::EvidenceViewerCompactionArchive.wire_id() {
            binding.evidence_viewer_archive_public_key
        } else {
            None
        };
    let mut observed = ProviderObservationWireV1 {
        binding: binding.clone(),
        metadata_digest: [0; 32],
        signer_metadata,
        moderation_quarantine_active_key_id,
        provider_ingest_signer_binding: None,
        provider_ingest_source_provider_ids: Vec::new(),
        potr_signer_public_key: Vec::new(),
        evidence_viewer_receipt_signer_public_key,
        evidence_viewer_archive_id,
        evidence_viewer_archive_public_key,
    };
    refresh_metadata_digest(&mut observed);
    observed
}

fn refresh_metadata_digest(observed: &mut ProviderObservationWireV1) {
    observed.metadata_digest = provider_metadata_digest(
        &observed.signer_metadata,
        &observed.moderation_quarantine_active_key_id,
        &observed.provider_ingest_signer_binding,
        &observed.provider_ingest_source_provider_ids,
        &observed.potr_signer_public_key,
        &observed.evidence_viewer_receipt_signer_public_key,
        &observed.evidence_viewer_archive_id,
        &observed.evidence_viewer_archive_public_key,
    )
    .expect("encode mutated test provider metadata");
}

fn validated_test_operation(binding: Binding, operation: u16, payload: Vec<u8>) -> Operation {
    let request = OperationFixture::for_binding(binding)
        .request(u64::from(operation) + 1, operation, payload)
        .expect("construct evidence-viewer operation");
    accept_request(&request);
    request
}

fn handshake_response(request: &HandshakeRequestV1) -> HandshakeResponseV1 {
    let observations = request
        .requested_catalog
        .iter()
        .map(observation)
        .collect::<Vec<_>>();
    let mut response = HandshakeResponseV1 {
        chain_id: request.chain_id.clone(),
        requested_catalog: request.requested_catalog.clone(),
        client_nonce: request.client_nonce,
        catalog_digest: request.catalog_digest,
        client_transcript_digest: request.client_transcript_digest,
        session_id: TEST_SESSION_ID,
        observations,
        server_transcript_digest: [0; 32],
    };
    reseal_handshake_response(&mut response);
    response
}

fn reseal_handshake_response(response: &mut HandshakeResponseV1) {
    let transcript = ServerTranscriptFieldsV1 {
        chain_id: response.chain_id.clone(),
        requested_catalog: response.requested_catalog.clone(),
        client_nonce: response.client_nonce,
        catalog_digest: response.catalog_digest,
        client_transcript_digest: response.client_transcript_digest,
        session_id: response.session_id,
        observations: response.observations.clone(),
    };
    response.server_transcript_digest =
        server_transcript_digest(&transcript).expect("seal test server transcript");
}

fn assert_valid_handshake_request(request: &HandshakeRequestV1) {
    assert_eq!(
        request.catalog_digest,
        catalog_digest(&request.requested_catalog).expect("digest test requested catalog")
    );
    let transcript = HandshakeTranscriptFieldsV1 {
        chain_id: request.chain_id.clone(),
        requested_catalog: request.requested_catalog.clone(),
        client_nonce: request.client_nonce,
        catalog_digest: request.catalog_digest,
    };
    assert_eq!(
        request.client_transcript_digest,
        client_transcript_digest(&transcript).expect("digest test client transcript")
    );
}

fn operation_response(request: &Operation, status: u8, result: Vec<u8>) -> OperationResponseV1 {
    let result_digest = operation_result_digest(&result);
    let mut response = OperationResponseV1 {
        session_id: request.session_id,
        request_id: request.request_id,
        request_digest: request.request_digest,
        observed_binding: request.binding.clone(),
        provider_metadata_digest: request.provider_metadata_digest,
        operation: request.operation,
        payload_digest: request.payload_digest,
        status,
        result_digest,
        result,
        response_digest: [0; 32],
    };
    reseal_response(&mut response);
    response
}

fn reseal_response(response: &mut OperationResponseV1) {
    let fields = OperationResponseFieldsV1 {
        session_id: response.session_id,
        request_id: response.request_id,
        request_digest: response.request_digest,
        observed_binding: response.observed_binding.clone(),
        provider_metadata_digest: response.provider_metadata_digest,
        operation: response.operation,
        payload_digest: response.payload_digest,
        status: response.status,
        result_digest: response.result_digest,
        result_len: u64::try_from(response.result.len()).expect("test result length fits u64"),
    };
    response.response_digest = operation_response_digest(&fields).expect("reseal test response");
}

fn bind_fake_broker() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    EndpointPolicy,
    UnixListener,
) {
    let directory = tempfile::tempdir().expect("create fake broker directory");
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
        .expect("harden fake broker directory");
    let path = directory.path().join("runtime-provider-broker-v1.sock");
    let listener = UnixListener::bind(&path).expect("bind fake broker socket");
    set_socket_mode(&path).expect("set fake broker socket mode");
    let policy = EndpointPolicy::for_test(path.clone());
    (directory, path, policy, listener)
}

fn broker_server_endpoint() -> (tempfile::TempDir, PathBuf, EndpointPolicy) {
    let directory = tempfile::tempdir().expect("create broker server directory");
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
        .expect("harden broker server directory");
    let path = directory.path().join("runtime-provider-broker-v1.sock");
    let policy = EndpointPolicy::for_test(path.clone());
    (directory, path, policy)
}

fn replace_test_endpoint(path: &Path, policy: &EndpointPolicy) -> (UnixListener, SocketIdentity) {
    fs::remove_file(path).expect("unlink test broker endpoint");
    let replacement = UnixListener::bind(path).expect("bind replacement test broker endpoint");
    set_socket_mode(path).expect("harden replacement test broker endpoint");
    let identity = endpoint_identity(policy).expect("inspect replacement test broker endpoint");
    (replacement, identity)
}

type RunningEmptyBroker = (
    Arc<RuntimeProviderBrokerLifecycleV1>,
    mpsc::Receiver<Result<SocketIdentity, BrokerError>>,
    mpsc::Receiver<Result<(), ServerError>>,
    thread::JoinHandle<()>,
);

fn spawn_empty_broker(policy: &EndpointPolicy) -> RunningEmptyBroker {
    let server_policy = policy.clone();
    let ready_policy = policy.clone();
    let lifecycle = Arc::new(RuntimeProviderBrokerLifecycleV1::new());
    let server_lifecycle = Arc::clone(&lifecycle);
    let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
    let (result_sender, result_receiver) = mpsc::sync_channel(1);
    let server = thread::spawn(move || {
        let result = serve_with_policy_and_lifecycle(
            &Bindings::empty_for_test("server-test-chain"),
            Backends::new(),
            &server_policy,
            server_lifecycle,
            move || {
                ready_sender
                    .send(endpoint_identity(&ready_policy))
                    .expect("publish empty-broker readiness")
            },
        );
        result_sender
            .send(result)
            .expect("publish empty-broker result");
    });
    (lifecycle, ready_receiver, result_receiver, server)
}

struct RunningTestBroker {
    _directory: tempfile::TempDir,
    policy: EndpointPolicy,
    shutdown: Arc<RuntimeProviderBrokerLifecycleV1>,
    server: thread::JoinHandle<Result<(), ServerError>>,
}

impl RunningTestBroker {
    #[track_caller]
    fn stop(self, label: &str) {
        self.shutdown.request_shutdown();
        self.server
            .join()
            .unwrap_or_else(|_| panic!("join {label} broker thread"))
            .expect(label);
    }
}
