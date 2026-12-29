#[test]
fn gateway_and_pop_wires_enforce_bounds_and_mutation_ambiguity() {
    let acme_binding = plain_runtime_binding(Slot::GatewayAcmeClient, TEST_ACME_HANDLE);
    let acme_order = GatewayAcmeOrderRequestWireV1 {
        hostnames: vec!["gateway.example.com".to_owned()],
        account_email: Some("ops@example.com".to_owned()),
        directory_url: "https://acme.example.com/directory".to_owned(),
        dns_provider_id: Some("route53:production".to_owned()),
        dns01: true,
        tls_alpn_01: true,
    };
    validate_gateway_acme_order(&acme_order).expect("accept exact ACME order");
    let oversized_wildcard = format!(
        "*.{}.{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(60),
    );
    let mut invalid_acme_order = acme_order.clone();
    invalid_acme_order.hostnames = vec![oversized_wildcard];
    rejected((validate_gateway_acme_order(&invalid_acme_order)).err());
    let acme_request = validated_test_operation(
        acme_binding,
        OPERATION_GATEWAY_ACME_ORDER_CERTIFICATE_V1,
        encode_canonical(&acme_order, MAX_GATEWAY_ACME_FRAME_BYTES_V1)
            .expect("encode valid ACME order"),
    );
    let ambiguous = make_operation_response(
        &acme_request,
        STATUS_AMBIGUOUS_V1,
        canonical_unit(MAX_OPERATION_FRAME_BYTES_V1),
    )
    .expect("construct ACME ambiguous response");
    accept_response(&acme_request, &ambiguous);

    let compliance_binding =
        plain_runtime_binding(Slot::GatewayComplianceFeedTransport, TEST_COMPLIANCE_HANDLE);
    let compliance_request_wire = GatewayComplianceFetchRequestWireV1 {
        url: "https://feeds.example.com/catalog".to_owned(),
        pinned_addresses: vec![
            IpAddressWireV1::from("8.8.8.8".parse::<std::net::IpAddr>().expect("public IPv4")),
            IpAddressWireV1::from("9.9.9.9".parse::<std::net::IpAddr>().expect("public IPv4")),
        ],
        connect_timeout: DurationWireV1::from_duration(Duration::from_secs(5)),
        total_timeout: DurationWireV1::from_duration(Duration::from_secs(10)),
        max_encoded_bytes: 1024,
    };
    validate_gateway_compliance_fetch_request(&compliance_request_wire)
        .expect("canonical pinned public compliance request");
    let mut private_address = compliance_request_wire.clone();
    private_address.pinned_addresses = vec![IpAddressWireV1::from(
        "127.0.0.1".parse::<std::net::IpAddr>().expect("loopback"),
    )];
    rejected((validate_gateway_compliance_fetch_request(&private_address)).err());
    let compliance_request = validated_test_operation(
        compliance_binding,
        OPERATION_GATEWAY_COMPLIANCE_FETCH_V1,
        encode_canonical(
            &compliance_request_wire,
            MAX_GATEWAY_COMPLIANCE_FRAME_BYTES_V1,
        )
        .expect("encode valid compliance request"),
    );
    let invalid_ambiguity = operation_response(
        &compliance_request,
        STATUS_AMBIGUOUS_V1,
        canonical_unit(MAX_OPERATION_FRAME_BYTES_V1),
    );
    let invalid_frame = encode_frame(
        RESPONSE_FRAME,
        &invalid_ambiguity,
        MAX_GATEWAY_COMPLIANCE_FRAME_BYTES_V1,
    );
    assert!(
        invalid_frame.is_ok(),
        "the canonical invalid-status fixture is within the compliance wire cap"
    );
    protocol_err((validate_operation_response(&compliance_request, &invalid_ambiguity)).err());

    let pop_binding = pop_binding();
    let exact = pop_binding
        .pop_credential_runtime_binding
        .as_ref()
        .expect("PoP exact metadata");
    let pop_resolve = validated_test_operation(
        pop_binding.clone(),
        OPERATION_POP_RUNTIME_RESOLVE_V1,
        encode_canonical(exact, MAX_POP_RUNTIME_FRAME_BYTES_V1).expect("encode exact PoP binding"),
    );
    let ambiguous_resolve = make_operation_response(
        &pop_resolve,
        STATUS_AMBIGUOUS_V1,
        canonical_unit(MAX_OPERATION_FRAME_BYTES_V1),
    )
    .expect("construct PoP resolve ambiguity");
    accept_response(&pop_resolve, &ambiguous_resolve);
    let pop_wrap = validated_test_operation(
        pop_binding,
        OPERATION_POP_WALLET_WRAP_DEK_V1,
        encode_canonical(
            &PopWalletWrapDekRequestWireV1 {
                context: [0x91; 32],
                dek: [0x92; 32],
            },
            MAX_POP_RUNTIME_FRAME_BYTES_V1,
        )
        .expect("encode PoP KMS wrap request"),
    );
    let ambiguous_wrap = make_operation_response(
        &pop_wrap,
        STATUS_AMBIGUOUS_V1,
        canonical_unit(MAX_OPERATION_FRAME_BYTES_V1),
    )
    .expect("construct PoP wrap ambiguity");
    accept_response(&pop_wrap, &ambiguous_wrap);
}

#[test]
fn reputation_runtime_bindings_and_observations_are_exactly_slot_shaped() {
    let slots = [
        (Slot::ReputationJournalTransactionSubmitter, 32),
        (Slot::ReputationThresholdSigner, 33),
        (Slot::ReputationGovernanceDag, 34),
        (Slot::ReputationJournalCheckpoint, 50),
    ];
    for (slot, wire_id) in slots {
        assert_eq!(slot.wire_id(), wire_id);
        let catalog = reputation_catalog(slot);
        let binding = reputation_binding(slot);
        accept_binding(&binding);
        accept_observation(&binding, &observation(&binding));
        assert_state_error(&catalog, Backends::new(), ServerError::BackendSetMismatch);
        prepared_state(&catalog, reputation_backends(slot, false));
        assert_state_error(
            &catalog,
            reputation_backends(slot, true),
            ServerError::BindingMismatch,
        );

        let mut zero_revision = binding.clone();
        zero_revision.revision = Some(0);
        let mut zero_digest = binding.clone();
        zero_digest.policy_digest = Some([0; 32]);
        let mut role_confused = binding;
        role_confused.stream_token_signer_public_key = Some(TEST_SIGNER_KEY);
        for invalid in [&zero_revision, &zero_digest, &role_confused] {
            binding_case(
                validate_wire_binding(invalid).err(),
                format_args!("{slot:?}"),
            );
        }
    }
}

#[test]
fn reputation_checkpoint_load_is_bounded_and_slot_exact() {
    const LOAD: u16 = OPERATION_REPUTATION_JOURNAL_CHECKPOINT_LOAD_V1;
    const COMPARE: u16 = OPERATION_REPUTATION_JOURNAL_CHECKPOINT_COMPARE_AND_SWAP_V1;
    const LIMIT: usize = MAX_REPUTATION_JOURNAL_CHECKPOINT_FRAME_BYTES_V1;
    assert_eq!((LOAD, COMPARE), (101, 102));
    assert_known_operations(&[LOAD, COMPARE], LIMIT);
    for operation in [LOAD, COMPARE] {
        assert_eq!(
            operation_decode_policy(operation),
            REPUTATION_DECODE_POLICY_V1
        );
    }

    let slot = Slot::ReputationJournalCheckpoint;
    let catalog = reputation_catalog(slot);
    let state = prepared_state(&catalog, reputation_backends(slot, false));
    let binding = state.catalog[0].clone();
    let load = OperationFixture::bind(&state, TEST_SESSION_ID, LOAD, LIMIT, "checkpoint load");
    let compare = OperationFixture::bind(&state, TEST_SESSION_ID, COMPARE, LIMIT, "checkpoint CAS");
    let mut wrong_profile = binding.clone();
    wrong_profile.revision = Some(2);
    binding_err((validate_wire_binding(&wrong_profile)).err());
    let payload = encode_canonical(&CHECKPOINT_LOAD_REQUEST_VERSION_V1, LIMIT)
        .expect("encode checkpoint load request");
    assert_eq!(
        payload.len(),
        norito::core::Header::SIZE + core::mem::size_of::<u8>()
    );
    let request = load.raw_request(1, payload);
    assert_ne!(request.session_id, [0; 32]);
    assert_ne!(request.request_id, 0);
    assert_ne!(request.provider_metadata_digest, [0; 32]);
    assert_eq!(
        operation_payload_digest(&request.payload),
        request.payload_digest,
        "checkpoint load payload digest"
    );
    accept_binding(&request.binding);
    let request_fields = OperationRequestFieldsV1 {
        session_id: request.session_id,
        request_id: request.request_id,
        binding: request.binding.clone(),
        provider_metadata_digest: request.provider_metadata_digest,
        operation: request.operation,
        payload_digest: request.payload_digest,
        payload_len: u64::try_from(request.payload.len())
            .expect("checkpoint load payload length fits u64"),
    };
    assert_eq!(
        operation_request_digest(&request_fields).expect("digest checkpoint load request fields"),
        request.request_digest,
        "checkpoint load request digest"
    );
    assert_eq!(
        decode_canonical::<u8>(&request.payload, LIMIT,).expect("decode checkpoint load payload"),
        CHECKPOINT_LOAD_REQUEST_VERSION_V1
    );
    validate_operation_payload(&request, None).expect("validate checkpoint load operation payload");
    accept_request(&request);
    let result = dispatch_server_operation(&state, &request).expect("dispatch checkpoint load");
    assert_eq!(
        decode_canonical::<Option<Vec<u8>>>(&result, LIMIT,).expect("decode empty checkpoint head"),
        None
    );
    accept_result(&request, STATUS_OK_V1, &result);

    let unsupported_version = CHECKPOINT_LOAD_REQUEST_VERSION_V1 ^ u8::MAX;
    load.assert_invalid(2, &unsupported_version, BrokerError::Rejected);
    let mut trailing_payload = request.payload.clone();
    trailing_payload.push(0);
    let trailing = load.raw_request(3, trailing_payload);
    protocol_err((validate_operation_request(&trailing)).err());

    let malformed_compare = encode_canonical(
        &ReputationJournalCheckpointCompareAndSwapRequestWireV1 {
            expected_revision: Some([0; 32]),
            next_record: vec![0],
        },
        LIMIT,
    )
    .expect("encode malformed checkpoint CAS");
    let malformed_compare = compare.raw_request(4, malformed_compare);
    rejected((validate_operation_request(&malformed_compare)).err());
    let ambiguous_compare = make_operation_response(
        &malformed_compare,
        STATUS_AMBIGUOUS_V1,
        canonical_unit(MAX_OPERATION_FRAME_BYTES_V1),
    )
    .expect("construct checkpoint CAS ambiguity");
    accept_response(&malformed_compare, &ambiguous_compare);

    let journal_binding = reputation_binding(Slot::ReputationJournalTransactionSubmitter);
    let cross_slot = OperationFixture::for_binding(journal_binding)
        .canonical(
            5,
            OPERATION_REPUTATION_JOURNAL_CHECKPOINT_LOAD_V1,
            &CHECKPOINT_LOAD_REQUEST_VERSION_V1,
            MAX_REPUTATION_JOURNAL_CHECKPOINT_FRAME_BYTES_V1,
            "encode cross-slot checkpoint load",
        )
        .expect("seal cross-slot checkpoint load");
    binding_err((validate_operation_request(&cross_slot)).err());
}

#[test]
fn reputation_runtime_operations_are_strict_and_reconcile_exact_keys() {
    const SUPPORTS: u16 = OPERATION_REPUTATION_JOURNAL_SUPPORTS_AUTHORITY_V1;
    const SUBMIT: u16 = OPERATION_REPUTATION_JOURNAL_SUBMIT_V1;
    const THRESHOLD: u16 = REPUTATION_THRESHOLD;
    const GOVERNANCE: u16 = OPERATION_REPUTATION_GOVERNANCE_RECONCILE_V1;
    const LIMIT: usize = REPUTATION_FRAME;
    assert_eq!((SUPPORTS, SUBMIT, THRESHOLD, GOVERNANCE), (16, 17, 18, 19));
    assert_known_operations(&[SUPPORTS, SUBMIT, THRESHOLD, GOVERNANCE], LIMIT);

    let authority_keypair = ed25519_keypair(0x88);
    let authority = AccountId::new(authority_keypair.public_key().clone());
    let supports_payload = encode_canonical(
        &ReputationJournalSupportsAuthorityRequestWireV1 {
            authority: authority.clone(),
        },
        LIMIT,
    )
    .expect("encode supports-authority request");
    let journal_state = prepared_state(
        &reputation_catalog(Slot::ReputationJournalTransactionSubmitter),
        reputation_backends(Slot::ReputationJournalTransactionSubmitter, false),
    );
    binding_case(
        ensure_reputation_session_chain(
            &model::ChainId::from("cross-chain"),
            &journal_state.chain_id,
        )
        .err(),
        format_args!("the journal submitter cannot be used as a cross-chain deputy"),
    );
    let supports_operation = OperationFixture::bind(
        &journal_state,
        TEST_SESSION_ID,
        SUPPORTS,
        LIMIT,
        "supports authority",
    );
    let (supports, supports_result) = supports_operation.dispatch_raw(1, supports_payload.clone());
    accept_result(&supports, STATUS_OK_V1, &supports_result);
    assert!(supports_operation.decode::<bool>(&supports_result));

    let drifting_journal_state = prepared_state(
        &reputation_catalog(Slot::ReputationJournalTransactionSubmitter),
        Backends::new().with_reputation_journal_transaction_submitter(Arc::new(
            ReputationProvider::journal(true),
        )),
    );
    let drifting_supports = OperationFixture::bind(
        &drifting_journal_state,
        TEST_SESSION_ID,
        SUPPORTS,
        LIMIT,
        "drifting supports authority",
    )
    .validated_raw(1, supports_payload.clone());
    stale_case(
        dispatch_server_operation(&drifting_journal_state, &drifting_supports).err(),
        format_args!("read-only post-operation qualification drift is definitive"),
    );

    let mut trailing_supports = supports_payload.clone();
    trailing_supports.push(0);
    let trailing = supports_operation.raw_request(2, trailing_supports);
    assert!(validate_operation_request(&trailing).is_err());

    let malformed_submit = ReputationJournalTransactionRequestWireV1 {
        sequence: 0,
        chain_id: model::ChainId::from("server-test-chain"),
        authority: authority.clone(),
        event_id: model::sorafs::reputation::ReputationJournalEventIdV1::ZERO,
        source_id: model::sorafs::reputation::ReputationJournalSourceIdV1::ZERO,
        attempt: 0,
        idempotency_key: [0; 32],
        instruction_kind: 0,
        canonical_instruction: Vec::new(),
    };
    OperationFixture::bind(
        &journal_state,
        TEST_SESSION_ID,
        SUBMIT,
        LIMIT,
        "malformed journal submit",
    )
    .assert_invalid(3, &malformed_submit, BrokerError::Rejected);

    use reputation::ReputationJournalTransactionSubmitOutcomeV1;
    for outcome in [
        ReputationJournalTransactionSubmitOutcomeV1::Queued {
            receipt: [0x71; 32],
        },
        ReputationJournalTransactionSubmitOutcomeV1::NotQueued {
            receipt: [0x72; 32],
        },
        ReputationJournalTransactionSubmitOutcomeV1::Ambiguous {
            receipt: [0x73; 32],
        },
    ] {
        let wire = reputation_journal_submit_result_to_wire(outcome)
            .expect("encode reputation journal result");
        assert_eq!(
            reputation_journal_submit_result_from_wire(wire),
            Ok(outcome)
        );
    }
    rejected(
        (reputation_journal_submit_result_from_wire(
            ReputationJournalTransactionSubmitResultWireV1 {
                outcome: 1,
                receipt: [0; 32],
            },
        ))
        .err(),
    );

    let threshold_request = make_threshold_request();
    let threshold_payload = encode_canonical(
        &reputation_threshold_request_to_wire(&threshold_request)
            .expect("project reputation threshold request"),
        LIMIT,
    )
    .expect("encode reputation threshold request");
    let mut cross_chain_threshold_request = threshold_request.clone();
    cross_chain_threshold_request.material.chain_id = model::ChainId::from("cross-chain");
    cross_chain_threshold_request.material_digest = reputation_hash_canonical(
        b"sorafs-reputation-unsigned-material-delivery-v1",
        &cross_chain_threshold_request.material,
    )
    .expect("digest cross-chain reputation threshold material");
    cross_chain_threshold_request.idempotency_key = reputation_publication_idempotency_key(
        b"sorafs-reputation-threshold-signing-operation-v1",
        cross_chain_threshold_request.sequence,
        cross_chain_threshold_request.material_digest,
        None,
    )
    .expect("derive cross-chain threshold idempotency key");
    let threshold_state = reconciler_state(
        Slot::ReputationThresholdSigner,
        Arc::new(ReputationProvider::threshold(false)),
    );
    let threshold_operation = OperationFixture::bind(
        &threshold_state,
        TEST_SESSION_ID,
        THRESHOLD,
        LIMIT,
        "threshold reconcile",
    );
    let cross_chain_threshold = threshold_operation.validated(
        3,
        &reputation_threshold_request_to_wire(&cross_chain_threshold_request)
            .expect("project cross-chain reputation threshold request"),
    );
    binding_case(
        dispatch_server_operation(&threshold_state, &cross_chain_threshold).err(),
        format_args!("the threshold signer cannot be used as a cross-chain deputy"),
    );
    let governance_request = make_governance_request();
    let governance_payload = encode_canonical(
        &reputation_governance_request_to_wire(&governance_request)
            .expect("project reputation governance request"),
        LIMIT,
    )
    .expect("encode reputation governance request");
    for (slot, operation_code, payload, idempotency_key, label) in [
        (
            Slot::ReputationThresholdSigner,
            THRESHOLD,
            threshold_payload.as_slice(),
            threshold_request.idempotency_key,
            "threshold reconcile",
        ),
        (
            Slot::ReputationGovernanceDag,
            GOVERNANCE,
            governance_payload.as_slice(),
            governance_request.idempotency_key,
            "governance reconcile",
        ),
    ] {
        let exact = Arc::new(match slot {
            Slot::ReputationThresholdSigner => ReputationProvider::threshold(false),
            Slot::ReputationGovernanceDag => ReputationProvider::governance(false),
            _ => unreachable!(),
        });
        let state = reconciler_state(slot, exact.clone());
        let operation =
            OperationFixture::bind(&state, TEST_SESSION_ID, operation_code, LIMIT, label);
        assert_reconcile_retries(&operation, payload, exact.as_ref(), idempotency_key, label);

        let drifting = Arc::new(match slot {
            Slot::ReputationThresholdSigner => ReputationProvider::threshold(true),
            Slot::ReputationGovernanceDag => ReputationProvider::governance(true),
            _ => unreachable!(),
        });
        let drifting_state = reconciler_state(slot, drifting);
        let drifting_operation = OperationFixture::bind(
            &drifting_state,
            TEST_SESSION_ID,
            operation_code,
            LIMIT,
            label,
        )
        .validated_raw(1, payload.to_vec());
        ambiguous_case(
            dispatch_server_operation(&drifting_state, &drifting_operation).err(),
            format_args!("post-{label} qualification drift is ambiguous"),
        );
    }

    let threshold_binding = reputation_binding(Slot::ReputationThresholdSigner);
    let operations = OperationFixture::for_binding(threshold_binding);
    let cross_slot = operations
        .request(
            9,
            OPERATION_REPUTATION_GOVERNANCE_RECONCILE_V1,
            governance_payload,
        )
        .expect("seal cross-slot reputation request");
    binding_err((validate_operation_request(&cross_slot)).err());

    let mut trailing_threshold = threshold_payload;
    trailing_threshold.push(0);
    let trailing_threshold = operations
        .request(10, REPUTATION_THRESHOLD, trailing_threshold)
        .expect("seal trailing threshold request");
    assert!(validate_operation_request(&trailing_threshold).is_err());
}

#[test]
fn reputation_qualification_results_are_exactly_bound() {
    for (slot, request_id) in [
        (Slot::ReputationJournalTransactionSubmitter, 1),
        (Slot::ReputationThresholdSigner, 2),
        (Slot::ReputationGovernanceDag, 3),
        (Slot::ReputationJournalCheckpoint, 4),
    ] {
        let binding = reputation_binding(slot);
        let operation = OperationFixture::for_binding(binding.clone())
            .canonical(
                request_id,
                OPERATION_QUALIFY_V1,
                &(),
                MAX_OPERATION_FRAME_BYTES_V1,
                "encode qualification request",
            )
            .expect("seal reputation qualification operation");
        accept_request(&operation);

        let revision = binding.revision.expect("qualification revision");
        let policy_digest = binding.policy_digest.expect("qualification policy digest");
        let exact = qualification_result(revision, policy_digest);
        let exact = encode_canonical(&exact, MAX_OPERATION_FRAME_BYTES_V1)
            .expect("encode exact reputation qualification");
        accept_result(&operation, STATUS_OK_V1, &exact);

        let stale = qualification_result(revision.saturating_add(1), policy_digest);
        let stale = encode_canonical(&stale, MAX_OPERATION_FRAME_BYTES_V1)
            .expect("encode stale reputation qualification");
        protocol_case(
            validate_operation_result(&operation, STATUS_OK_V1, &stale).err(),
            format_args!("{slot:?}"),
        );

        let mut trailing = exact;
        trailing.push(0);
        protocol_case(
            validate_operation_result(&operation, STATUS_OK_V1, &trailing).err(),
            format_args!("{slot:?}"),
        );
    }
}

#[test]
fn reputation_runtime_result_shapes_and_ambiguity_are_exact() {
    let threshold_request = make_threshold_request();
    let threshold_binding = reputation_binding(Slot::ReputationThresholdSigner);
    let threshold_operation = OperationFixture::for_binding(threshold_binding)
        .canonical(
            1,
            REPUTATION_THRESHOLD,
            &reputation_threshold_request_to_wire(&threshold_request)
                .expect("project threshold request"),
            REPUTATION_FRAME,
            "encode threshold request",
        )
        .expect("seal threshold operation");
    accept_request(&threshold_operation);

    let pending = ReputationReconcileResultWireV1 {
        outcome: 0,
        canonical_result: Vec::new(),
        failure_receipt: [0; 32],
    };
    let pending =
        encode_canonical(&pending, REPUTATION_FRAME).expect("encode pending reconciliation");
    accept_result(&threshold_operation, STATUS_OK_V1, &pending);

    for invalid in [
        ReputationReconcileResultWireV1 {
            outcome: 0,
            canonical_result: Vec::new(),
            failure_receipt: [0x61; 32],
        },
        ReputationReconcileResultWireV1 {
            outcome: 1,
            canonical_result: Vec::new(),
            failure_receipt: [0; 32],
        },
        ReputationReconcileResultWireV1 {
            outcome: 2,
            canonical_result: Vec::new(),
            failure_receipt: [0; 32],
        },
    ] {
        let invalid = encode_canonical(&invalid, REPUTATION_FRAME)
            .expect("encode invalid reconciliation result");
        protocol_err(
            (validate_operation_result(&threshold_operation, STATUS_OK_V1, &invalid)).err(),
        );
    }

    let unit = canonical_unit(MAX_OPERATION_FRAME_BYTES_V1);
    accept_result(&threshold_operation, STATUS_AMBIGUOUS_V1, &unit);

    let governance_request = make_governance_request();
    let governance_binding = reputation_binding(Slot::ReputationGovernanceDag);
    let governance_operation = OperationFixture::for_binding(governance_binding)
        .canonical(
            2,
            OPERATION_REPUTATION_GOVERNANCE_RECONCILE_V1,
            &reputation_governance_request_to_wire(&governance_request)
                .expect("project governance request"),
            REPUTATION_FRAME,
            "encode governance request",
        )
        .expect("seal governance operation");
    accept_request(&governance_operation);
    accept_result(&governance_operation, STATUS_AMBIGUOUS_V1, &unit);

    let journal_binding = reputation_binding(Slot::ReputationJournalTransactionSubmitter);
    let authority_keypair = ed25519_keypair(0x89);
    let mut journal_operation = OperationFixture::for_binding(journal_binding)
        .canonical(
            3,
            OPERATION_REPUTATION_JOURNAL_SUPPORTS_AUTHORITY_V1,
            &ReputationJournalSupportsAuthorityRequestWireV1 {
                authority: AccountId::new(authority_keypair.public_key().clone()),
            },
            REPUTATION_FRAME,
            "encode supports-authority request",
        )
        .expect("seal supports-authority operation");
    accept_request(&journal_operation);
    protocol_case(
        validate_operation_result(&journal_operation, STATUS_AMBIGUOUS_V1, &unit).err(),
        format_args!("read-only authority probing cannot be ambiguous"),
    );
    journal_operation.operation = OPERATION_REPUTATION_JOURNAL_SUBMIT_V1;
    accept_result(&journal_operation, STATUS_AMBIGUOUS_V1, &unit);
}

#[test]
fn evidence_viewer_wire_bindings_and_observations_are_exactly_slot_shaped() {
    validate_exact_backend_set(&[], &Backends::new()).expect("accept empty backend set");
    for slot in [
        Slot::EvidenceViewerWebAuthn,
        Slot::EvidenceViewerGrantAuthority,
        Slot::EvidenceViewerReceiptSigner,
        Slot::EvidenceViewerErasure,
        Slot::EvidenceViewerCheckpointStore,
        Slot::EvidenceViewerCompactionArchive,
        Slot::EvidenceViewerTransparencyPublisher,
    ] {
        let binding = evidence_viewer_binding(slot);
        accept_binding(&binding);
        accept_observation(&binding, &observation(&binding));
        server_case(
            validate_exact_backend_set(std::slice::from_ref(&binding), &Backends::new()).err(),
            ServerError::BackendSetMismatch,
        );

        let mut confused = binding.clone();
        confused.slot = if slot == Slot::EvidenceViewerErasure {
            Slot::EvidenceViewerWebAuthn.wire_id()
        } else {
            Slot::EvidenceViewerErasure.wire_id()
        };
        binding_case(
            validate_wire_binding(&confused).err(),
            format_args!("{slot:?}"),
        );
    }

    let receipt = evidence_viewer_binding(Slot::EvidenceViewerReceiptSigner);
    let mut substituted_receipt = observation(&receipt);
    substituted_receipt.evidence_viewer_receipt_signer_public_key = Some([0xEE; 32]);
    refresh_metadata_digest(&mut substituted_receipt);
    binding_err((validate_observation(&receipt, &substituted_receipt)).err());

    let archive = evidence_viewer_binding(Slot::EvidenceViewerCompactionArchive);
    let mut substituted_archive = observation(&archive);
    substituted_archive.evidence_viewer_archive_id = Some([0xEF; 32]);
    refresh_metadata_digest(&mut substituted_archive);
    binding_err((validate_observation(&archive, &substituted_archive)).err());
}

#[test]
fn evidence_transparency_ambiguity_reconnects_for_readback_without_replay() {
    let catalog = transparency_catalog();
    let backend = Arc::new(TransparencyPublisher::default());
    let broker = start_native_signer_server(
        catalog.clone(),
        Backends::new().with_evidence_viewer_transparency_publisher(backend.clone()),
    );
    let dependencies =
        resolve(&catalog, &broker.policy).expect("resolve transparency-publisher proxy");
    let publisher = dependencies
        .sorafs_evidence_viewer_transparency_publisher
        .as_ref()
        .expect("resolved transparency publisher");

    assert_eq!(
        publisher.compare_and_publish(&transparency_body()),
        Err(evidence_transparency::EvidenceViewerTransparencyPublisherExternalErrorV1::Ambiguous,)
    );
    assert_eq!(
        backend.compare_calls.load(Ordering::Acquire),
        1,
        "an ambiguous mutation must never be replayed"
    );
    assert_eq!(
        publisher
            .qualification()
            .expect("requalify over the fresh broker session"),
        evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1::new(7, TEST_POLICY_DIGEST),
    );
    assert_eq!(
        publisher.load_head(),
        Ok(None),
        "fresh authoritative readback must remain available"
    );
    assert_eq!(
        backend.compare_calls.load(Ordering::Acquire),
        1,
        "qualification and readback must not replay the mutation"
    );

    drop(dependencies);
    broker.stop("transparency publisher");
}

#[test]
fn evidence_viewer_operations_are_bounded_canonical_and_ambiguity_typed() {
    let webauthn = evidence_viewer_binding(Slot::EvidenceViewerWebAuthn);
    let grants = evidence_viewer_binding(Slot::EvidenceViewerGrantAuthority);
    let receipt = evidence_viewer_binding(Slot::EvidenceViewerReceiptSigner);
    let erasure = evidence_viewer_binding(Slot::EvidenceViewerErasure);
    let checkpoint = evidence_viewer_binding(Slot::EvidenceViewerCheckpointStore);
    let archive = evidence_viewer_binding(Slot::EvidenceViewerCompactionArchive);
    let publisher = evidence_viewer_binding(Slot::EvidenceViewerTransparencyPublisher);
    for operation in 40..=50 {
        assert!(operation_is_known(operation));
        assert!(operation_frame_limit(operation) <= EVIDENCE_BULK);
    }
    assert_known_operations(
        &[
            OPERATION_EVIDENCE_VIEWER_TRANSPARENCY_LOAD_V1,
            OPERATION_EVIDENCE_VIEWER_TRANSPARENCY_COMPARE_AND_PUBLISH_V1,
        ],
        EVIDENCE_BULK,
    );
    assert_eq!(
        broker_error_status(BrokerError::Ambiguous),
        Some((STATUS_AMBIGUOUS_V1, true)),
        "mutation ambiguity must retire the authenticated session"
    );
    let qualify_publisher = validated_test_operation(
        publisher,
        OPERATION_QUALIFY_V1,
        canonical_unit(EVIDENCE_CONTROL),
    );
    accept_request(&qualify_publisher);

    let now_unix_ms = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_millis(),
    )
    .expect("timestamp fits u64");
    let claims = evidence_viewer::EvidenceViewerGrantClaimsV1 {
        session_id: [0x11; 16],
        case_id: "case-1".to_owned(),
        round_id: "round-1".to_owned(),
        quarantine_id: [0x12; 16],
        viewer_account: "viewer".to_owned(),
        role: evidence_viewer::EvidenceViewerRoleV1::Juror,
        purpose_digest: [0x13; 32],
        generation: 1,
        issued_at_unix_ms: now_unix_ms,
        expires_at_unix_ms: now_unix_ms + 60_000,
    };
    let checkpoint_record = evidence_viewer::EvidenceViewerCheckpointStoreRecordV1 {
        version: evidence_viewer::EVIDENCE_VIEWER_CHECKPOINT_STORE_RECORD_VERSION_V1,
        generation: 1,
        predecessor_revision: None,
        predecessor_checkpoint_digest: None,
        checkpoint_digest: [0x21; 32],
        checkpoint_bytes: vec![0x22],
        checkpoint_store_handle: checkpoint.handle.clone(),
        checkpoint_store_revision: checkpoint.revision.expect("revision"),
        checkpoint_store_policy_digest: checkpoint.policy_digest.expect("policy digest"),
        signer_handle: "hsm://sorafs/evidence-viewer/receipt-primary".to_owned(),
        signer_public_key: TEST_SIGNER_KEY,
        signature: [0x23; 64],
        revision: [0x24; 32],
    };
    let checkpoint_record_bytes = encode_canonical(
        &checkpoint_record,
        evidence_viewer_checkpoint_record_limit(&checkpoint).expect("checkpoint record limit"),
    )
    .expect("encode checkpoint record");

    let mut mutating = Vec::new();
    mutating.push(validated_test_operation(
        webauthn.clone(),
        OPERATION_EVIDENCE_VIEWER_ISSUE_CHALLENGE_V1,
        encode_canonical(
            &EvidenceViewerIssueChallengeRequestWireV1 {
                binding_digest: [0x31; 32],
                issued_at_unix_ms: now_unix_ms,
                expires_at_unix_ms: now_unix_ms + 60_000,
            },
            EVIDENCE_CONTROL,
        )
        .expect("encode challenge issue"),
    ));
    mutating.push(validated_test_operation(
        webauthn,
        OPERATION_EVIDENCE_VIEWER_VERIFY_AND_CONSUME_V1,
        encode_canonical(
            &EvidenceViewerVerifyAndConsumeRequestWireV1 {
                challenge: b"challenge-secret".to_vec(),
                assertion: vec![0x32],
                binding_digest: [0x33; 32],
                rp_id: "review.example".to_owned(),
                allowed_origins: vec!["https://review.example".to_owned()],
                now_unix_ms,
            },
            EVIDENCE_CONTROL,
        )
        .expect("encode WebAuthn verification"),
    ));
    mutating.push(validated_test_operation(
        grants.clone(),
        OPERATION_EVIDENCE_VIEWER_GRANT_ISSUE_V1,
        encode_canonical(
            &EvidenceViewerGrantIssueRequestWireV1 {
                claims: claims.clone(),
            },
            MAX_EVIDENCE_VIEWER_CLAIMS_BYTES_V1,
        )
        .expect("encode grant issue"),
    ));
    mutating.push(validated_test_operation(
        grants.clone(),
        OPERATION_EVIDENCE_VIEWER_GRANT_REVOKE_V1,
        encode_canonical(
            &EvidenceViewerGrantRevokeRequestWireV1 {
                token_digest: [0x34; 32],
            },
            EVIDENCE_CONTROL,
        )
        .expect("encode grant revocation"),
    ));
    mutating.push(validated_test_operation(
        erasure,
        OPERATION_EVIDENCE_VIEWER_ERASE_V1,
        encode_canonical(
            &EvidenceViewerEraseRequestWireV1 {
                operation_id: [0x35; 32],
                quarantine_id: [0x36; 16],
                object_id: [0x37; 16],
                evidence_digest: [0x38; 32],
            },
            EVIDENCE_CONTROL,
        )
        .expect("encode erasure"),
    ));
    mutating.push(validated_test_operation(
        checkpoint.clone(),
        OPERATION_EVIDENCE_VIEWER_CHECKPOINT_COMPARE_AND_SWAP_V1,
        encode_canonical(
            &EvidenceViewerCheckpointCompareAndSwapRequestWireV1 {
                expected_revision: None,
                next_record: checkpoint_record_bytes,
            },
            EVIDENCE_BULK,
        )
        .expect("encode checkpoint CAS"),
    ));
    mutating.push(validated_test_operation(
        archive.clone(),
        OPERATION_EVIDENCE_VIEWER_ARCHIVE_INSTALL_V1,
        encode_canonical(
            &EvidenceViewerArchiveInstallRequestWireV1 {
                operation_id: [0x39; 32],
                receipt_message: [0x3A; 32],
                canonical_artifact: vec![0x3B],
            },
            EVIDENCE_BULK,
        )
        .expect("encode archive install"),
    ));
    let unit = canonical_unit(EVIDENCE_CONTROL);
    for request in &mutating {
        accept_result(request, STATUS_AMBIGUOUS_V1, &unit);
    }

    let readonly = [
        validated_test_operation(
            grants,
            OPERATION_EVIDENCE_VIEWER_GRANT_VERIFY_V1,
            encode_canonical(
                &EvidenceViewerGrantVerifyRequestWireV1 {
                    token: b"grant-secret".to_vec(),
                    claims,
                    now_unix_ms: now_unix_ms + 1,
                },
                EVIDENCE_CONTROL,
            )
            .expect("encode grant verification"),
        ),
        validated_test_operation(
            receipt,
            OPERATION_EVIDENCE_VIEWER_RECEIPT_SIGN_V1,
            encode_canonical(
                &SignRequestWireV1 {
                    payload: vec![0x41],
                },
                EVIDENCE_CONTROL,
            )
            .expect("encode receipt sign"),
        ),
        validated_test_operation(
            checkpoint,
            OPERATION_EVIDENCE_VIEWER_CHECKPOINT_LOAD_V1,
            unit.clone(),
        ),
        validated_test_operation(
            archive,
            OPERATION_EVIDENCE_VIEWER_ARCHIVE_READ_V1,
            encode_canonical(
                &EvidenceViewerArchiveReadRequestWireV1 {
                    operation_id: [0x42; 32],
                },
                EVIDENCE_CONTROL,
            )
            .expect("encode archive read"),
        ),
    ];
    for request in readonly {
        protocol_case(
            validate_operation_result(&request, STATUS_AMBIGUOUS_V1, &unit).err(),
            format_args!("operation {}", request.operation),
        );
    }

    let redacted = format!(
        "{:?}",
        EvidenceViewerVerifyAndConsumeRequestWireV1 {
            challenge: b"challenge-secret".to_vec(),
            assertion: b"assertion-secret".to_vec(),
            binding_digest: [0x43; 32],
            rp_id: "review.example".to_owned(),
            allowed_origins: vec!["https://review.example".to_owned()],
            now_unix_ms,
        }
    );
    assert!(!redacted.contains("challenge-secret"));
    assert!(!redacted.contains("assertion-secret"));
}

#[test]
fn provider_ingest_wire_roles_bind_exact_public_policy() {
    let mut source = provider_binding(
        Slot::ProviderIngestAuthenticatedSource,
        TEST_SOURCE_HANDLE,
        5,
        [0xB1; 32],
    );
    source.provider_ingest_source_limits = Some(ProviderIngestSourceLimitsWireV1 {
        operation_timeout_ms: 30_000,
        max_content_bytes: 64 * 1024 * 1024,
        max_source_providers: 8,
        max_concurrent_streams: 2,
    });
    accept_binding(&source);
    let mut source_observation = observation(&source);
    source_observation.provider_ingest_source_provider_ids = TEST_SOURCE_PROVIDER_IDS.to_vec();
    refresh_metadata_digest(&mut source_observation);
    accept_observation(&source, &source_observation);
    source_observation
        .provider_ingest_source_provider_ids
        .swap(0, 1);
    refresh_metadata_digest(&mut source_observation);
    binding_err((validate_observation(&source, &source_observation)).err());

    let exact_signer = provider_ingest_signer_binding();
    let mut resolver = provider_binding(
        Slot::ProviderIngestCompletionSignerResolver,
        "hsm://sorafs/provider-ingest/resolver-primary",
        6,
        [0xB2; 32],
    );
    resolver.provider_ingest_signer_binding = Some(exact_signer.clone());
    resolver.provider_ingest_max_signed_transaction_bytes = Some(1024 * 1024);
    accept_binding(&resolver);
    let mut exact_minimum = resolver.clone();
    exact_minimum.provider_ingest_max_signed_transaction_bytes =
        Some(provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_MIN);
    accept_binding(&exact_minimum);
    let mut below_minimum = resolver.clone();
    below_minimum.provider_ingest_max_signed_transaction_bytes =
        Some(provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_MIN - 1);
    binding_err((validate_wire_binding(&below_minimum)).err());

    let mut leaf = resolver.clone();
    leaf.slot = Slot::ProviderIngestCompletionSigner.wire_id();
    leaf.handle = exact_signer.runtime_handle.clone();
    leaf.revision = Some(exact_signer.adapter_revision);
    leaf.policy_digest = Some(exact_signer.signer_policy_digest);
    accept_binding(&leaf);

    let mut substituted = leaf.clone();
    substituted
        .provider_ingest_signer_binding
        .as_mut()
        .expect("detailed signer binding")
        .algorithm = 99;
    protocol_err((validate_wire_binding(&substituted)).err());

    let mut checkpoint = provider_binding(
        Slot::ProviderIngestCheckpointStore,
        "sealed://sorafs/provider-ingest/checkpoint-primary",
        7,
        [0xA7; 32],
    );
    checkpoint.provider_ingest_checkpoint_max_bytes = Some(64 * 1024 * 1024);
    accept_binding(&checkpoint);
    let checkpoint_operations =
        OperationFixture::new(TEST_SESSION_ID, checkpoint.clone(), [0xC7; 32]);
    let checkpoint_load_payload =
        encode_canonical(&CHECKPOINT_LOAD_REQUEST_VERSION_V1, INGEST_CHECKPOINT_FRAME)
            .expect("encode provider-ingest checkpoint load");
    assert_eq!(
        checkpoint_load_payload.len(),
        norito::core::Header::SIZE + core::mem::size_of::<u8>()
    );
    assert_eq!(
        decode_canonical::<u8>(&checkpoint_load_payload, INGEST_CHECKPOINT_FRAME,)
            .expect("decode provider-ingest checkpoint load"),
        CHECKPOINT_LOAD_REQUEST_VERSION_V1
    );
    let checkpoint_load = checkpoint_operations
        .request(3, INGEST_CHECKPOINT_LOAD, checkpoint_load_payload.clone())
        .expect("seal provider-ingest checkpoint load");
    accept_request(&checkpoint_load);
    let unsupported_version = CHECKPOINT_LOAD_REQUEST_VERSION_V1 ^ u8::MAX;
    let alternate_checkpoint_load = checkpoint_operations
        .canonical(
            4,
            INGEST_CHECKPOINT_LOAD,
            &unsupported_version,
            INGEST_CHECKPOINT_FRAME,
            "encode alternate provider-ingest checkpoint load version",
        )
        .expect("seal alternate provider-ingest checkpoint load version");
    rejected((validate_operation_request(&alternate_checkpoint_load)).err());
    let mut trailing_checkpoint_load_payload = checkpoint_load_payload.clone();
    trailing_checkpoint_load_payload.push(0);
    let trailing_checkpoint_load = checkpoint_operations
        .request(5, INGEST_CHECKPOINT_LOAD, trailing_checkpoint_load_payload)
        .expect("seal trailing provider-ingest checkpoint load payload");
    protocol_err((validate_operation_request(&trailing_checkpoint_load)).err());
    let cross_slot_checkpoint_load =
        OperationFixture::new(TEST_SESSION_ID, source.clone(), [0xC8; 32])
            .request(6, INGEST_CHECKPOINT_LOAD, checkpoint_load_payload)
            .expect("seal cross-slot provider-ingest checkpoint load");
    binding_err((validate_operation_request(&cross_slot_checkpoint_load)).err());

    let retention = provider_binding(
        Slot::ProviderIngestRetentionAuthority,
        "sealed://sorafs/provider-ingest/retention-primary",
        9,
        [0xC9; 32],
    );
    accept_binding(&retention);

    assert_known_operations(
        &[
            OPERATION_PROVIDER_INGEST_RESOLVER_READINESS_V1,
            OPERATION_PROVIDER_INGEST_RESOLVE_SIGNER_V1,
            OPERATION_PROVIDER_INGEST_SOURCE_READINESS_V1,
        ],
        MAX_PROVIDER_INGEST_CONTROL_FRAME_BYTES_V1,
    );
    assert_known_operations(
        &[OPERATION_PROVIDER_INGEST_SIGN_V1],
        MAX_PROVIDER_INGEST_SIGNER_FRAME_BYTES_V1,
    );
    assert_known_operations(
        &[INGEST_CHECKPOINT_LOAD, INGEST_CHECKPOINT_CAS],
        INGEST_CHECKPOINT_FRAME,
    );
    assert_known_operations(
        &[
            OPERATION_PROVIDER_INGEST_RETENTION_LOAD_V1,
            OPERATION_PROVIDER_INGEST_RETENTION_COMPARE_AND_SWAP_V1,
        ],
        MAX_PROVIDER_INGEST_RETENTION_FRAME_BYTES_V1,
    );
    assert_known_operations(
        &[OPERATION_PROVIDER_INGEST_SOURCE_FETCH_V1],
        MAX_PROVIDER_INGEST_SOURCE_INITIAL_FRAME_BYTES_V1,
    );
    for operation in
        OPERATION_PROVIDER_INGEST_RESOLVER_READINESS_V1..=OPERATION_PROVIDER_INGEST_SOURCE_FETCH_V1
    {
        assert!(
            operation_frame_limit(operation) <= MAX_OPERATION_FRAME_BYTES_V1,
            "provider-ingest operation {operation} must stay within the process raw-frame ceiling"
        );
    }

    let signer_owner = AccountId::new(
        iroha_crypto::PublicKey::from_bytes(iroha_crypto::Algorithm::Ed25519, &TEST_SIGNER_KEY)
            .expect("provider-ingest signer public key"),
    );
    let signer_operations = OperationFixture::new(TEST_SESSION_ID, leaf.clone(), [0xB3; 32]);
    let signer_context = completion_context(signer_owner.clone());
    let admitted_payload = completion_payload(signer_owner.clone());
    let admitted_payload = completion_payload_bytes(&leaf, &admitted_payload);
    let admitted_request = signer_operations
        .canonical(
            1,
            OPERATION_PROVIDER_INGEST_SIGN_V1,
            &ProviderIngestSignRequestWireV1 {
                context: provider_ingest_signer_context_to_wire(&signer_context)
                    .expect("encode provider-ingest signer context"),
                transaction_payload: admitted_payload,
            },
            MAX_OPERATION_FRAME_BYTES_V1,
            "encode provider-ingest sign request",
        )
        .expect("build provider-ingest sign operation");
    accept_request(&admitted_request);
    validate_operation_request_for_session(&admitted_request, "server-test-chain")
        .expect("accept session-bound provider sign request");
    binding_err((validate_operation_request_for_session(&admitted_request, "other-chain")).err());

    let mut substituted_instruction = completion_instruction(signer_owner.clone());
    substituted_instruction.expected_assignment_revision += 1;
    let substituted_payload = completion_payload_with_instruction(
        "server-test-chain",
        signer_owner,
        substituted_instruction.into(),
    );
    let substituted_payload = completion_payload_bytes(&leaf, &substituted_payload);
    let substituted_request = signer_operations
        .canonical(
            2,
            OPERATION_PROVIDER_INGEST_SIGN_V1,
            &ProviderIngestSignRequestWireV1 {
                context: provider_ingest_signer_context_to_wire(&signer_context)
                    .expect("encode provider-ingest signer context"),
                transaction_payload: substituted_payload,
            },
            MAX_OPERATION_FRAME_BYTES_V1,
            "encode substituted provider-ingest sign request",
        )
        .expect("build substituted provider-ingest sign operation");
    binding_err((validate_operation_request(&substituted_request)).err());
    binding_err(
        (validate_operation_request_for_session(&substituted_request, "server-test-chain")).err(),
    );

    let owner = AccountId::new(completion_keypair().public_key().clone());
    let context = completion_context(owner.clone());
    let exact_payload = completion_payload(owner.clone());
    assert_completion(&exact_payload, &context, Ok(()));
    let cross_chain_payload = TransactionBuilder::new(
        model::ChainId::from("other-chain"),
        owner.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .into_payload()
    .expect("build cross-chain provider-ingest payload");
    binding_err(
        (ensure_provider_ingest_completion_payload(
            &cross_chain_payload,
            &context,
            "server-test-chain",
        ))
        .err(),
    );
}

#[test]
fn provider_ingest_signer_wire_pins_exact_assignment_revision() {
    let owner = AccountId::new(completion_keypair().public_key().clone());
    let context = completion_context(owner.clone());
    let wire = provider_ingest_signer_context_to_wire(&context)
        .expect("encode exact provider-ingest signer context");
    assert_eq!(
        provider_ingest_signer_context_from_wire(&wire),
        Ok(context.clone())
    );

    let payload = completion_payload(owner);
    assert_completion(&payload, &context, Ok(()));

    let mut substituted = wire;
    substituted.expected_assignment_revision += 1;
    let substituted = provider_ingest_signer_context_from_wire(&substituted)
        .expect("decode production-shaped substituted context");
    binding_err(
        (ensure_provider_ingest_completion_payload(&payload, &substituted, "server-test-chain"))
            .err(),
    );

    let mut zero = provider_ingest_signer_context_to_wire(&context)
        .expect("encode exact provider-ingest signer context");
    zero.expected_assignment_revision = 0;
    rejected((provider_ingest_signer_context_from_wire(&zero)).err());
}

#[test]
fn provider_ingest_completion_signer_accepts_only_exact_completion_schema() {
    let owner = AccountId::new(completion_keypair().public_key().clone());
    let context = completion_context(owner.clone());
    let exact = completion_payload(owner.clone());
    assert_completion(&exact, &context, Ok(()));

    let other_executable = completion_payload_with_executable(
        "server-test-chain",
        owner.clone(),
        Executable::Ivm(model::transaction::IvmBytecode::from_compiled(vec![1])),
    );
    assert_completion(&other_executable, &context, Err(BrokerError::Rejected));

    let wrong_instruction = completion_payload_with_instruction(
        "server-test-chain",
        owner.clone(),
        model::isi::Log::new(
            model::Level::INFO,
            "not a provider-ingest completion".into(),
        )
        .into(),
    );
    assert_completion(&wrong_instruction, &context, Err(BrokerError::Rejected));

    let completion = completion_instruction(owner.clone());
    let batch = completion_payload_with_executable(
        "server-test-chain",
        owner.clone(),
        Executable::Batch(
            vec![ExecutableBatchItem::Instruction(InstructionBox::from(
                completion.clone(),
            ))]
            .into(),
        ),
    );
    assert_completion(&batch, &context, Err(BrokerError::Rejected));

    let extra_instruction = completion_payload_with_executable(
        "server-test-chain",
        owner.clone(),
        Executable::Instructions(
            vec![
                InstructionBox::from(completion.clone()),
                InstructionBox::from(model::isi::Log::new(
                    model::Level::INFO,
                    "extra instruction".into(),
                )),
            ]
            .into(),
        ),
    );
    assert_completion(&extra_instruction, &context, Err(BrokerError::Rejected));

    let other_owner = AccountId::new(ed25519_keypair(0x43).public_key().clone());
    for mutation in 0..5 {
        let mut mismatched = completion.clone();
        let payload_owner = if mutation == 0 { &other_owner } else { &owner };
        match mutation {
            0 => {}
            1 => mismatched.expected_authority.provider_owner = other_owner.clone(),
            2 => mismatched.expected_authority.signer_policy.policy_digest[0] ^= 1,
            3 => mismatched.finalized_anchor.block_hash[0] ^= 1,
            4 => mismatched.expected_assignment_revision += 1,
            _ => unreachable!(),
        }
        assert_completion_instruction(
            payload_owner,
            &context,
            mismatched,
            BrokerError::BindingMismatch,
        );
    }

    for mutation in 0..6 {
        let mut malformed = completion.clone();
        match mutation {
            0 => malformed.order_id = model::sorafs::pin_registry::ReplicationOrderId::new([0; 32]),
            1 => malformed.provider_id = model::sorafs::capacity::ProviderId::new([0; 32]),
            2 => malformed.completion_epoch = 0,
            3 => malformed.expected_assignment_revision = 0,
            4 => malformed.finalized_anchor.height = 0,
            5 => malformed.finalized_anchor.block_hash = [0; 32],
            _ => unreachable!(),
        }
        assert_completion_instruction(&owner, &context, malformed, BrokerError::Rejected);
    }
}

#[test]
fn provider_ingest_completion_signer_rejects_signed_envelope_sidecars() {
    let keypair = completion_keypair();
    let owner = AccountId::new(keypair.public_key().clone());
    let context = completion_context(owner.clone());
    let payload = completion_payload(owner.clone());
    let exact = TransactionBuilder::from_payload(payload.clone())
        .expect("rebuild exact provider-ingest payload")
        .try_sign(keypair.private_key())
        .expect("sign exact provider-ingest completion");
    assert_eq!(
        ensure_provider_ingest_completion_transaction(&exact, &context, "server-test-chain",),
        Ok(())
    );

    let attachments =
        model::proof::ProofAttachmentList::try_from(vec![model::proof::ProofAttachment::new_ref(
            "halo2/ipa".into(),
            model::proof::ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
            model::proof::VerifyingKeyId::new("halo2/ipa", "vk_1"),
        )])
        .expect("one attachment is a valid bounded proof list");
    let attached = TransactionBuilder::from_payload(payload)
        .expect("rebuild attached provider-ingest payload")
        .with_attachments(attachments)
        .try_sign(keypair.private_key())
        .expect("sign attached provider-ingest completion");
    rejected(
        (ensure_provider_ingest_completion_transaction(&attached, &context, "server-test-chain"))
            .err(),
    );

    let mut multisig = exact;
    multisig.set_multisig_signatures(model::transaction::signed::MultisigSignatures::new(
        Vec::new(),
    ));
    rejected(
        (ensure_provider_ingest_completion_transaction(&multisig, &context, "server-test-chain"))
            .err(),
    );
}

#[test]
fn operation_response_rejects_session_order_slot_binding_and_digest_confusion() {
    let unit = canonical_unit(MAX_OPERATION_FRAME_BYTES_V1);
    decode_canonical::<()>(&unit, MAX_OPERATION_FRAME_BYTES_V1).expect("decode canonical unit");

    let binding = signer_binding();
    let operations = OperationFixture::for_binding(binding);
    let (request, response) = sign_exchange(&operations, 9, vec![1, 2, 3]);
    accept_request(&request);
    accept_response(&request, &response);

    for mutation in 0..11 {
        let mut confused = response.clone();
        match mutation {
            0 => confused.session_id[0] ^= 1,
            1 => confused.request_id -= 1,
            2 => confused.request_id += 1,
            3 => confused.request_digest[0] ^= 1,
            4 => confused.observed_binding.slot += 1,
            5 => confused.observed_binding.handle.push('x'),
            6 => confused.observed_binding.revision = Some(8),
            7 => confused.provider_metadata_digest[0] ^= 1,
            8 => confused.operation += 1,
            9 => confused.payload_digest[0] ^= 1,
            10 => confused.observed_binding.policy_digest = Some([0x72; 32]),
            _ => unreachable!(),
        }
        reseal_response(&mut confused);
        protocol_case(
            validate_operation_response(&request, &confused).err(),
            format_args!("mutation {mutation} must fail"),
        );
    }

    let mut wrong_result_digest = response.clone();
    wrong_result_digest.result_digest[0] ^= 1;
    reseal_response(&mut wrong_result_digest);
    protocol_err((validate_operation_response(&request, &wrong_result_digest)).err());
    let mut wrong_response_digest = response;
    wrong_response_digest.response_digest[0] ^= 1;
    protocol_err((validate_operation_response(&request, &wrong_response_digest)).err());
    let diagnostic_leak =
        operation_response(&request, STATUS_REJECTED_V1, b"provider secret".to_vec());
    protocol_case(
        validate_operation_response(&request, &diagnostic_leak).err(),
        format_args!("provider diagnostics must never cross the broker boundary"),
    );

    let mut corrupt_request = request;
    corrupt_request.payload.push(4);
    protocol_err((validate_operation_request(&corrupt_request)).err());

    let load_payload = encode_canonical(
        &SealedLoadRequestWireV1 { slot: 1 },
        MAX_OPERATION_FRAME_BYTES_V1,
    )
    .expect("encode mismatched load payload");
    let mismatched = operations
        .request(10, OPERATION_SEALED_LOAD_V1, load_payload)
        .expect("build structurally bound mismatched request");
    binding_err((validate_operation_request(&mismatched)).err());
}

#[test]
fn production_endpoint_policy_pins_non_root_service_uid() {
    let policy =
        EndpointPolicy::for_service_uid(PathBuf::from(STOCK_BROKER_ENDPOINT_V1), 42_424, true);
    assert_eq!(policy.expected_service_uid, 42_424);
    assert_eq!(verify_peer_uid(42_424, 42_424), Ok(()));
    unavailable_case(
        verify_peer_uid(42_425, 42_424).err(),
        format_args!("supplementary-group access never substitutes for the pinned service UID"),
    );
}

#[test]
fn shipped_taira_validator_unit_owns_private_runtime_directory() {
    let unit = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../configs/soranexus/taira/taira-irohad.service"
    ));
    for directive in [
        "User=iroha",
        "Group=iroha",
        "RuntimeDirectory=iroha",
        "RuntimeDirectoryMode=0700",
    ] {
        assert!(
            unit.lines().any(|line| line == directive),
            "shipped validator unit must contain {directive}"
        );
    }
}

#[test]
fn endpoint_policy_rejects_outage_mode_owner_symlink_and_path_substitution() {
    let production = EndpointPolicy::production();
    assert_eq!(production.path, PathBuf::from(STOCK_BROKER_ENDPOINT_V1));
    assert_eq!(
        production.expected_service_uid,
        rustix::process::geteuid().as_raw()
    );
    assert_eq!(production.socket_mode, STOCK_BROKER_SOCKET_MODE_V1);
    assert!(production.verify_all_ancestors);

    let (_directory, path, policy, listener) = bind_fake_broker();
    let first = endpoint_identity(&policy).expect("accept hardened socket");

    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).expect("loosen test socket");
    unavailable_err((endpoint_identity(&policy)).err());
    set_socket_mode(&path).expect("restore test socket mode");

    let mut wrong_owner = policy.clone();
    wrong_owner.expected_service_uid = wrong_owner.expected_service_uid.wrapping_add(1);
    unavailable_err((endpoint_identity(&wrong_owner)).err());
    unavailable_case(
        verify_peer_uid(
            policy.expected_service_uid.wrapping_add(1),
            policy.expected_service_uid,
        )
        .err(),
        format_args!("a substituted peer credential must fail closed"),
    );

    let symlink_path = path.with_extension("link");
    symlink(&path, &symlink_path).expect("create test socket symlink");
    unavailable_err((endpoint_identity(&EndpointPolicy::for_test(symlink_path))).err());

    let (replacement, second) = replace_test_endpoint(&path, &policy);
    assert_ne!(first, second, "device/inode substitution must be visible");
    drop(listener);
    drop(replacement);

    let missing = EndpointPolicy::for_test(path.with_extension("missing"));
    assert!(matches!(
        connect_verified(&missing),
        Err(BrokerError::Unavailable)
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_socket_device_identity_preserves_signed_dev_t_bits() {
    assert_eq!(
        socket_device_identity_from_raw(-1),
        u64::MAX,
        "the stat identity must use MetadataExt::dev()'s signed-to-u64 conversion"
    );
    assert_eq!(
        socket_device_identity_from_raw(i32::MIN),
        i32::MIN as u64,
        "valid high-bit macOS device identities must not be rejected"
    );
}

#[test]
fn fake_broker_qualifies_signs_and_enforces_monotonic_request_ids() {
    let (_directory, _path, policy, listener) = bind_fake_broker();
    let server = thread::spawn(move || {
        let mut peer = FakePeer::authenticated(listener);
        peer.qualify(1, "encode qualification result");

        let sign = peer.expect_operation(2, OPERATION_SIGN_V1);
        let decoded =
            decode_canonical::<SignRequestWireV1>(&sign.payload, MAX_OPERATION_FRAME_BYTES_V1)
                .expect("decode sign request");
        assert_eq!(decoded.payload, b"canonical-governance-payload");
        peer.respond(
            &sign,
            STATUS_OK_V1,
            &SignResultWireV1 {
                signature: [0x55; 64],
            },
            MAX_OPERATION_FRAME_BYTES_V1,
            "encode signature result",
        );

        peer.qualify(3, "encode second qualification result");
    });

    let signer = connect_fake_signer(&policy);
    assert_eq!(
        signer.live_qualification().expect("qualify signer"),
        node::GovernanceDagRuntimeProviderQualificationV1::new(7, TEST_POLICY_DIGEST)
    );
    assert_eq!(
        node::GovernanceDagRuntimeSigner::sign(&signer, b"canonical-governance-payload")
            .expect("sign through broker"),
        [0x55; 64]
    );
    node::GovernanceDagRuntimeSigner::qualification(&signer).expect("requalify signer");
    server.join().expect("join fake broker");
}

#[test]
fn fake_broker_resolves_and_operates_moderation_quarantine_wrapper() {
    let (_directory, _path, policy, listener) = bind_fake_broker();
    let context_digest = [0x31; 32];
    let dek = [0x52; 32];
    let wrapped_dek = vec![0xA7; MAX_MODERATION_QUARANTINE_WRAPPED_DEK_BYTES_V1];
    let expected_wrapped_dek = wrapped_dek.clone();
    let server = thread::spawn(move || {
        let (mut peer, handshake) = FakePeer::accept(listener);
        assert_eq!(handshake.requested_catalog, vec![moderation_binding()]);
        peer.send_handshake(&handshake_response(&handshake));

        for request_id in 1..=2 {
            let qualify = peer.expect_operation(request_id, OPERATION_QUALIFY_V1);
            decode_canonical::<()>(&qualify.payload, MAX_OPERATION_FRAME_BYTES_V1)
                .expect("decode moderation qualification request");
            peer.respond_qualification(&qualify, "encode moderation qualification result");
        }

        let wrap = peer.expect_operation(3, MOD_WRAP);
        assert_eq!(
            decode_canonical::<ModerationQuarantineWrapDekRequestWireV1>(&wrap.payload, MOD_BYTES,)
                .expect("decode moderation wrap request"),
            ModerationQuarantineWrapDekRequestWireV1 {
                context_digest,
                dek,
            }
        );
        peer.respond(
            &wrap,
            STATUS_OK_V1,
            &ModerationQuarantineWrapDekResultWireV1 {
                wrapped_dek: wrapped_dek.clone(),
            },
            MOD_BYTES,
            "encode moderation wrapped DEK",
        );

        let unwrap = peer.expect_operation(4, MOD_UNWRAP);
        assert_eq!(
            decode_nested_canonical::<ModerationQuarantineUnwrapDekRequestWireV1>(
                &unwrap.payload,
                MOD_BYTES,
            )
            .expect("decode moderation unwrap request"),
            ModerationQuarantineUnwrapDekRequestWireV1 {
                key_id: TEST_MODERATION_KEY_ID.to_owned(),
                context_digest,
                wrapped_dek,
            }
        );
        peer.respond(
            &unwrap,
            STATUS_OK_V1,
            &ModerationQuarantineUnwrapDekResultWireV1 { dek },
            MOD_BYTES,
            "encode moderation unwrapped DEK",
        );
    });

    let dependencies = resolve(&moderation_catalog(), &policy)
        .expect("resolve moderation quarantine broker wrapper");
    let key_wrapper = dependencies
        .moderation_quarantine_key_wrapper
        .expect("moderation wrapper dependency");
    assert_eq!(
        key_wrapper
            .qualification()
            .expect("requalify moderation wrapper"),
        node::ModerationQuarantineKeyProviderQualificationV1::new(7, TEST_POLICY_DIGEST,)
    );
    assert_eq!(key_wrapper.active_key_id(), TEST_MODERATION_KEY_ID);
    assert_eq!(
        key_wrapper
            .wrap_dek(context_digest, &dek)
            .expect("wrap DEK through broker"),
        expected_wrapped_dek
    );
    assert_eq!(
        key_wrapper
            .unwrap_dek(
                TEST_MODERATION_KEY_ID,
                context_digest,
                &expected_wrapped_dek,
            )
            .expect("unwrap DEK through broker"),
        dek
    );
    server.join().expect("join fake moderation broker");
}

#[test]
fn moderation_wrap_disconnect_is_ambiguous_and_never_replayed() {
    let (_directory, _path, policy, listener) = bind_fake_broker();
    let seen_operations = Arc::new(AtomicU64::new(0));
    let server_seen = Arc::clone(&seen_operations);
    let server = thread::spawn(move || {
        let (mut peer, handshake) = FakePeer::accept(listener);
        assert_eq!(handshake.requested_catalog, vec![moderation_binding()]);
        peer.send_handshake(&handshake_response(&handshake));

        let qualify = peer.read_operation();
        server_seen.fetch_add(1, Ordering::SeqCst);
        peer.respond_qualification(&qualify, "encode moderation qualification");

        let wrap = peer.read_operation();
        server_seen.fetch_add(1, Ordering::SeqCst);
        assert_eq!(wrap.operation, MOD_WRAP);
        peer.stream
            .shutdown(std::net::Shutdown::Both)
            .expect("drop wrap response after dispatch");
    });

    let dependencies = resolve(&moderation_catalog(), &policy).expect("resolve moderation wrapper");
    let key_wrapper = dependencies
        .moderation_quarantine_key_wrapper
        .expect("moderation wrapper dependency");
    let context_digest = [0x31; 32];
    let dek = [0x52; 32];
    assert_eq!(
        key_wrapper.wrap_dek(context_digest, &dek),
        Err(node::ModerationQuarantineKeyOperationErrorV1::Ambiguous)
    );
    assert_eq!(
        key_wrapper.wrap_dek(context_digest, &dek),
        Err(node::ModerationQuarantineKeyOperationErrorV1::Unavailable),
        "the poisoned session must reject locally rather than replay"
    );
    server.join().expect("join disconnecting broker");
    assert_eq!(
        seen_operations.load(Ordering::SeqCst),
        2,
        "only qualification and the single dispatched wrap reach the provider"
    );
}

#[test]
fn moderation_provider_unavailable_status_remains_definitive() {
    let (_directory, _path, policy, listener) = bind_fake_broker();
    let server = thread::spawn(move || {
        let mut peer = FakePeer::authenticated(listener);
        peer.qualify(1, "encode moderation qualification");

        let wrap = peer.read_operation();
        peer.respond(
            &wrap,
            STATUS_UNAVAILABLE_V1,
            &(),
            MAX_OPERATION_FRAME_BYTES_V1,
            "encode payload-free unavailable result",
        );
    });

    let dependencies = resolve(&moderation_catalog(), &policy).expect("resolve moderation wrapper");
    let key_wrapper = dependencies
        .moderation_quarantine_key_wrapper
        .expect("moderation wrapper dependency");
    assert_eq!(
        key_wrapper.wrap_dek([0x31; 32], &[0x52; 32]),
        Err(node::ModerationQuarantineKeyOperationErrorV1::Unavailable),
        "an authenticated provider-unavailable response proves no wrap completed"
    );
    server.join().expect("join unavailable broker");
}

#[test]
fn reputation_threshold_disconnect_is_ambiguous_and_never_replayed() {
    let (_directory, _path, policy, listener) = bind_fake_broker();
    let seen = Arc::new(AtomicU64::new(0));
    let server_seen = Arc::clone(&seen);
    let server = thread::spawn(move || {
        let mut peer = FakePeer::authenticated(listener);
        let qualify = peer.read_operation();
        server_seen.fetch_add(1, Ordering::SeqCst);
        assert_eq!(qualify.operation, OPERATION_QUALIFY_V1);
        assert_eq!(
            qualify.binding.slot,
            Slot::ReputationThresholdSigner.wire_id()
        );
        peer.respond_qualification(&qualify, "encode reputation threshold qualification");

        let reconcile = peer.read_operation();
        server_seen.fetch_add(1, Ordering::SeqCst);
        assert_eq!(reconcile.operation, REPUTATION_THRESHOLD);
        peer.stream
            .shutdown(std::net::Shutdown::Both)
            .expect("drop reputation threshold response after dispatch");
    });

    let dependencies = resolve(
        &reputation_catalog(Slot::ReputationThresholdSigner),
        &policy,
    )
    .expect("resolve reputation threshold signer");
    let signer = dependencies
        .sorafs_reputation_threshold_signer
        .as_ref()
        .expect("reputation threshold dependency");
    let request = make_threshold_request();
    let first = reputation::ReputationThresholdSignerClientV1::reconcile_signature(
        signer.as_ref(),
        &request,
    )
    .expect_err("disconnect after dispatch is ambiguous");
    let second = reputation::ReputationThresholdSignerClientV1::reconcile_signature(
        signer.as_ref(),
        &request,
    )
    .expect_err("poisoned session rejects locally");
    assert_eq!(first.receipt(), request.idempotency_key);
    assert_eq!(second.receipt(), request.idempotency_key);
    server.join().expect("join disconnecting reputation broker");
    assert_eq!(
        seen.load(Ordering::SeqCst),
        2,
        "only qualification and one reconcile reach the provider"
    );
}

#[test]
fn fake_broker_rejects_drift_and_poisoned_session_without_replay() {
    let (_directory, _path, policy, listener) = bind_fake_broker();
    let seen = Arc::new(AtomicU64::new(0));
    let server_seen = Arc::clone(&seen);
    let server = thread::spawn(move || {
        let mut peer = FakePeer::authenticated(listener);
        let qualify = peer.read_operation();
        server_seen.fetch_add(1, Ordering::SeqCst);
        peer.respond(
            &qualify,
            STATUS_STALE_OR_REVOKED_V1,
            &(),
            MAX_OPERATION_FRAME_BYTES_V1,
            "encode redacted provider error",
        );
    });

    let signer = connect_fake_signer(&policy);
    assert_eq!(
        node::GovernanceDagRuntimeSigner::qualification(&signer),
        Err(ERROR_STALE_OR_REVOKED.to_owned())
    );
    assert_eq!(
        node::GovernanceDagRuntimeSigner::qualification(&signer),
        Err(ERROR_UNAVAILABLE.to_owned())
    );
    server.join().expect("join fake broker");
    assert_eq!(seen.load(Ordering::SeqCst), 1);
}

#[test]
fn fake_broker_reports_cas_ambiguity_and_never_retries() {
    let (_directory, _path, policy, listener) = bind_fake_broker();
    let seen = Arc::new(AtomicU64::new(0));
    let server_seen = Arc::clone(&seen);
    let server = thread::spawn(move || {
        let mut peer = FakePeer::authenticated(listener);
        let qualify = peer.read_operation();
        server_seen.fetch_add(1, Ordering::SeqCst);
        peer.respond_qualification(&qualify, "encode qualification result");

        let compare_and_swap = peer.read_operation();
        server_seen.fetch_add(1, Ordering::SeqCst);
        assert_eq!(compare_and_swap.request_id, 2);
        assert_eq!(
            compare_and_swap.operation,
            OPERATION_SEALED_COMPARE_AND_SWAP_V1
        );
        drop(peer);
    });

    let binding = checkpoint_binding();
    let (session, observations) =
        BrokerSession::connect(&policy, "test-chain", vec![binding.clone()])
            .expect("connect broker session");
    let store = GovernanceDagBrokerProvider {
        client: BoundBrokerClientV1::new(&session, &observations[0]),
        publisher_peer_id: Vec::new(),
        public_key: None,
    };
    store.live_qualification().expect("qualify store");
    let slot = node::GovernanceDagSealedStateSlot::PublishIntent;
    let next = node::GovernanceDagSealedStateRecord::new(slot, 1, vec![1, 2, 3]);
    assert_eq!(
        node::GovernanceDagSealedCheckpointStore::compare_and_swap(
            &store,
            slot,
            None,
            next.clone(),
        ),
        Err(ERROR_AMBIGUOUS.to_owned())
    );
    assert_eq!(
        node::GovernanceDagSealedCheckpointStore::compare_and_swap(&store, slot, None, next,),
        Err(ERROR_UNAVAILABLE.to_owned())
    );
    server.join().expect("join fake broker");
    assert_eq!(
        seen.load(Ordering::SeqCst),
        2,
        "the ambiguous mutation must not be replayed"
    );
}

#[test]
fn fake_broker_rejects_substituted_handshake_catalog() {
    let (_directory, _path, policy, listener) = bind_fake_broker();
    let server = thread::spawn(move || {
        let (mut peer, handshake) = FakePeer::accept(listener);
        let mut response = handshake_response(&handshake);
        response.requested_catalog[0]
            .handle
            .push_str("-substituted");
        response.observations[0].binding = response.requested_catalog[0].clone();
        reseal_handshake_response(&mut response);
        peer.send_handshake(&response);
    });
    assert!(matches!(
        BrokerSession::connect(&policy, "test-chain", vec![signer_binding()]),
        Err(BrokerError::BindingMismatch)
    ));
    server.join().expect("join fake broker");
}

#[test]
fn billing_catalog_requires_all_six_exact_backends() {
    for slot in BILLING_SLOTS {
        let catalog = qualified_catalog(slot, billing_handle(slot), 7);
        prepared_state(&catalog, billing_backends(slot, false));
        assert_state_error(&catalog, Backends::new(), ServerError::BackendSetMismatch);
        assert_state_error(
            &catalog,
            billing_backends(slot, true),
            ServerError::BindingMismatch,
        );
    }
}

#[test]
fn billing_runtime_operation_matrix_is_strict_and_bounded() {
    let unit = canonical_unit(MAX_BILLING_CONTROL_FRAME_BYTES_V1);
    for (index, slot) in BILLING_SLOTS.into_iter().enumerate() {
        accept_binding(&billing_binding(slot));
        let qualify = billing_operation_request(
            slot,
            u64::try_from(index + 1).expect("request id"),
            OPERATION_QUALIFY_V1,
            unit.clone(),
        );
        accept_request(&qualify);
        let readiness = billing_operation_request(
            slot,
            u64::try_from(index + 10).expect("request id"),
            OPERATION_BILLING_READINESS_V1,
            unit.clone(),
        );
        accept_request(&readiness);
    }

    for operation in OPERATION_BILLING_IDENTITY_V1..=OPERATION_BILLING_COMPARE_AND_SWAP_EPOCH_V1 {
        assert!(operation_is_known(operation));
        assert!(operation_frame_limit(operation) <= MAX_OPERATION_FRAME_BYTES_V1);
    }
    assert!(
        MAX_BILLING_RUNTIME_FRAME_BYTES_V1 < MAX_OPERATION_FRAME_BYTES_V1,
        "billing frames must not inherit the 512 MiB appeal-finance ceiling"
    );
    assert_eq!(
        operation_frame_limit(OPERATION_BILLING_QUERY_PAGE_V1),
        MAX_BILLING_RUNTIME_FRAME_BYTES_V1
    );
    assert_eq!(
        operation_frame_limit(OPERATION_BILLING_LOOKUP_PUBLICATION_V1),
        MAX_BILLING_RUNTIME_FRAME_BYTES_V1
    );
    assert_eq!(
        operation_frame_limit(OPERATION_BILLING_IDENTITY_V1),
        MAX_BILLING_CONTROL_FRAME_BYTES_V1
    );

    let epoch_identity = billing_operation_request(
        Slot::BillingEpochWitnessStore,
        30,
        OPERATION_BILLING_IDENTITY_V1,
        unit.clone(),
    );
    binding_case(
        validate_operation_request(&epoch_identity).err(),
        format_args!("the witness store rejects another slot's fabricated identity operation"),
    );

    let zero_digest = billing_operation_request(
        Slot::BillingStatementSigner,
        31,
        OPERATION_BILLING_SIGN_STATEMENT_DIGEST_V1,
        encode_canonical(
            &BillingSignDigestRequestWireV1 { digest: [0; 32] },
            MAX_BILLING_CONTROL_FRAME_BYTES_V1,
        )
        .expect("encode zero billing digest"),
    );
    rejected((validate_operation_request(&zero_digest)).err());
    let valid_digest = billing_operation_request(
        Slot::BillingStatementSigner,
        32,
        OPERATION_BILLING_SIGN_STATEMENT_DIGEST_V1,
        encode_canonical(
            &BillingSignDigestRequestWireV1 { digest: [0xB2; 32] },
            MAX_BILLING_CONTROL_FRAME_BYTES_V1,
        )
        .expect("encode billing digest"),
    );
    accept_request(&valid_digest);
    let substituted_role = billing_operation_request(
        Slot::BillingFinalizedQuery,
        33,
        OPERATION_BILLING_SIGN_STATEMENT_DIGEST_V1,
        valid_digest.payload.clone(),
    );
    binding_err((validate_operation_request(&substituted_role)).err());

    let mut publication = billing_operation_request(
        Slot::BillingStatementPublisher,
        34,
        OPERATION_BILLING_PUBLISH_STATEMENT_V1,
        unit.clone(),
    );
    accept_result(&publication, STATUS_AMBIGUOUS_V1, &unit);
    publication.operation = OPERATION_BILLING_LOOKUP_PUBLICATION_V1;
    protocol_case(
        validate_operation_result(&publication, STATUS_AMBIGUOUS_V1, &unit).err(),
        format_args!("read-only publication lookup cannot be ambiguous"),
    );

    let mut witness = billing_operation_request(
        Slot::BillingEpochWitnessStore,
        35,
        OPERATION_BILLING_COMPARE_AND_SWAP_EPOCH_V1,
        unit.clone(),
    );
    accept_result(&witness, STATUS_CONFLICT_V1, &unit);
    witness.operation = OPERATION_BILLING_LOAD_LATEST_EPOCH_V1;
    protocol_err((validate_operation_result(&witness, STATUS_CONFLICT_V1, &unit)).err());
}
