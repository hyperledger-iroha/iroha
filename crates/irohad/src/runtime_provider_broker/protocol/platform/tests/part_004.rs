#[test]
fn moderation_delivery_hard_cut_rejects_kind_canonical_and_bounds_before_provider() {
    use moderation::ModerationTerminalHandoffKindV1 as Kind;

    let handoff_boundary = Arc::new(DeliveryBoundary::handoff(Kind::Settlement));
    let handoff_state =
        make_handoff_state(Slot::ModerationSettlementHandoff, handoff_boundary.clone());
    let handoff_request = make_handoff_request(Kind::Settlement);
    let handoff_wire = moderation_handoff_request_to_wire(
        &handoff_request,
        Slot::ModerationSettlementHandoff.wire_id(),
    )
    .expect("project exact settlement handoff");
    let exact_handoff = delivery_operation(
        &handoff_state,
        1,
        HANDOFF_OP,
        encode_canonical(&handoff_wire, HANDOFF_FRAME).expect("encode exact settlement handoff"),
    );
    accept_request(&exact_handoff);

    let publication_state = make_handoff_state(
        Slot::ModerationPublicationHandoff,
        Arc::new(DeliveryBoundary::handoff(Kind::Publication)),
    );
    let wrong_kind = delivery_operation(
        &publication_state,
        2,
        HANDOFF_OP,
        encode_canonical(&handoff_wire, HANDOFF_FRAME).expect("encode kind-confused handoff"),
    );
    rejected((validate_operation_request(&wrong_kind)).err());

    let mut invalid_handoffs = Vec::new();
    let mut trailing_canonical = handoff_wire.clone();
    trailing_canonical.canonical_handoff.push(0);
    invalid_handoffs.push(trailing_canonical);
    let mut zero_identity = handoff_wire.clone();
    zero_identity.handoff.handoff_id = [0; 32];
    zero_identity.canonical_handoff =
        norito::to_bytes(&zero_identity.handoff).expect("encode zero-id handoff");
    invalid_handoffs.push(zero_identity);
    let mut oversized = handoff_wire.clone();
    oversized.canonical_handoff = vec![0xAA; MAX_MODERATION_HANDOFF_CANONICAL_BYTES_V1 + 1];
    invalid_handoffs.push(oversized);
    for (index, invalid) in invalid_handoffs.iter().enumerate() {
        let request = delivery_operation(
            &handoff_state,
            10 + index as u64,
            HANDOFF_OP,
            encode_canonical(invalid, HANDOFF_FRAME).expect("encode invalid handoff frame"),
        );
        assert!(
            validate_operation_request(&request).is_err(),
            "invalid handoff {index} must fail before provider use"
        );
    }
    let mut outer_trailing_payload = exact_handoff.payload.clone();
    outer_trailing_payload.push(0);
    let outer_trailing = delivery_operation(&handoff_state, 19, HANDOFF_OP, outer_trailing_payload);
    protocol_err((validate_operation_request(&outer_trailing)).err());
    assert_eq!(handoff_boundary.probe.delivery_count(), 0);

    let panel_boundary = Arc::new(DeliveryBoundary::panel());
    let panel_state = make_panel_state(panel_boundary.clone());
    let panel_request = make_panel_request();
    let panel_wire = moderation_panel_notification_request_to_wire(&panel_request)
        .expect("project exact panel notification");
    let exact_panel = delivery_operation(
        &panel_state,
        20,
        PANEL_OP,
        encode_canonical(&panel_wire, PANEL_FRAME).expect("encode exact panel notification"),
    );
    accept_request(&exact_panel);

    let mut invalid_panels = Vec::new();
    let mut trailing_canonical = panel_wire.clone();
    trailing_canonical.canonical_notification.push(0);
    invalid_panels.push(trailing_canonical);
    let mut zero_attempt = panel_wire.clone();
    zero_attempt.attempt = 0;
    invalid_panels.push(zero_attempt);
    let mut exhausted_attempt = panel_wire.clone();
    exhausted_attempt.attempt = exhausted_attempt.attempt_limit + 1;
    invalid_panels.push(exhausted_attempt);
    let mut stale_lease = panel_wire.clone();
    stale_lease.lease_expires_at_unix_ms = stale_lease.notification.source_occurred_at_unix_ms;
    invalid_panels.push(stale_lease);
    let mut oversized = panel_wire;
    oversized.canonical_notification =
        vec![0xBB; MAX_MODERATION_PANEL_NOTIFICATION_CANONICAL_BYTES_V1 + 1];
    invalid_panels.push(oversized);
    for (index, invalid) in invalid_panels.iter().enumerate() {
        let request = delivery_operation(
            &panel_state,
            30 + index as u64,
            PANEL_OP,
            encode_canonical(invalid, PANEL_FRAME)
                .expect("encode invalid panel-notification frame"),
        );
        assert!(
            validate_operation_request(&request).is_err(),
            "invalid panel request {index} must fail before provider use"
        );
    }
    assert_eq!(panel_boundary.probe.delivery_count(), 0);
}

#[test]
fn moderation_delivery_server_enforces_replay_failures_receipts_and_post_drift() {
    use moderation::ModerationTerminalHandoffKindV1 as Kind;
    use moderation_runtime::ModerationDurableHandoffRequestV1;

    let handoff_boundary = Arc::new(DeliveryBoundary::handoff(Kind::Settlement));
    let handoff_state =
        make_handoff_state(Slot::ModerationSettlementHandoff, handoff_boundary.clone());
    let handoff_request = make_handoff_request(Kind::Settlement);
    let handoff_payload =
        encode_handoff_request(&handoff_request, Slot::ModerationSettlementHandoff);
    let first = dispatch_test_operation(&handoff_state, 1, HANDOFF_OP, handoff_payload.clone())
        .expect("deliver settlement handoff");
    let second = dispatch_test_operation(&handoff_state, 2, HANDOFF_OP, handoff_payload)
        .expect("replay settlement handoff");
    assert_eq!(
        decode_canonical::<ModerationDurableHandoffOutcomeWireV1>(&first, HANDOFF_FRAME,)
            .expect("decode delivered outcome")
            .outcome,
        1
    );
    assert_eq!(
        decode_canonical::<ModerationDurableHandoffOutcomeWireV1>(&second, HANDOFF_FRAME,)
            .expect("decode replay outcome")
            .outcome,
        2
    );

    let mut conflicting_handoff = handoff_request.handoff.clone();
    conflicting_handoff.outcome_digest = [0x99; 32];
    let conflicting_request = ModerationDurableHandoffRequestV1 {
        canonical_handoff: norito::to_bytes(&conflicting_handoff)
            .expect("encode conflicting handoff"),
        handoff: conflicting_handoff,
    };
    rejected(
        (dispatch_test_operation(
            &handoff_state,
            3,
            HANDOFF_OP,
            encode_handoff_request(&conflicting_request, Slot::ModerationSettlementHandoff),
        ))
        .err(),
    );
    assert_eq!(handoff_boundary.probe.delivery_count(), 3);

    for (mode, expected) in delivery_failure_cases() {
        let state = make_handoff_state(
            Slot::ModerationSettlementHandoff,
            Arc::new(DeliveryBoundary::handoff(Kind::Settlement).with_mode(mode)),
        );
        let payload = encode_handoff_request(
            &make_handoff_request(Kind::Settlement),
            Slot::ModerationSettlementHandoff,
        );
        assert_eq!(
            dispatch_test_operation(&state, 1, HANDOFF_OP, payload,),
            Err(expected)
        );
    }

    let panel_boundary = Arc::new(DeliveryBoundary::panel());
    let panel_state = make_panel_state(panel_boundary.clone());
    let panel_request = make_panel_request();
    let panel_payload = encode_panel_request(&panel_request);
    let first = dispatch_test_operation(&panel_state, 10, PANEL_OP, panel_payload.clone())
        .expect("deliver panel notification");
    let second = dispatch_test_operation(&panel_state, 11, PANEL_OP, panel_payload)
        .expect("replay panel notification");
    let first = decode_canonical::<ModerationPanelNotificationReceiptWireV1>(&first, PANEL_FRAME)
        .expect("decode panel receipt");
    let second = decode_canonical::<ModerationPanelNotificationReceiptWireV1>(&second, PANEL_FRAME)
        .expect("decode replayed panel receipt");
    assert_eq!(first, second);
    assert_eq!(
        first.notification_id,
        panel_request.notification.notification_id
    );

    let mut conflicting_panel = make_panel_request();
    conflicting_panel.notification.source_operation_id = [0xA1; 32];
    conflicting_panel.canonical_notification = norito::to_bytes(&conflicting_panel.notification)
        .expect("encode conflicting panel notification");
    rejected(
        (dispatch_test_operation(
            &panel_state,
            12,
            PANEL_OP,
            encode_panel_request(&conflicting_panel),
        ))
        .err(),
    );
    assert_eq!(panel_boundary.probe.delivery_count(), 3);

    for (mode, expected) in delivery_failure_cases()
        .into_iter()
        .chain([(DeliveryMode::InvalidReceipt, BrokerError::Ambiguous)])
    {
        let state = make_panel_state(Arc::new(DeliveryBoundary::panel().with_mode(mode)));
        let payload = encode_panel_request(&make_panel_request());
        assert_eq!(
            dispatch_test_operation(&state, 1, PANEL_OP, payload,),
            Err(expected)
        );
    }
}

#[test]
fn moderation_delivery_round_trips_and_poisons_after_ambiguous_results() {
    use moderation::{
        ModerationPanelNotificationFailureV1 as PanelFailure,
        ModerationRuntimeProviderReadinessErrorV1 as ReadinessError,
        ModerationTerminalHandoffKindV1 as Kind,
    };
    use moderation_runtime::{
        ModerationDurableHandoffFailureV1 as HandoffFailure,
        ModerationDurableHandoffOutcomeV1 as HandoffOutcome,
    };

    for (slot, kind) in [
        (Slot::ModerationSettlementHandoff, Kind::Settlement),
        (Slot::ModerationPublicationHandoff, Kind::Publication),
    ] {
        let catalog = delivery_catalog(slot);
        let backends = match slot {
            Slot::ModerationSettlementHandoff => Backends::new()
                .with_moderation_settlement_handoff(Arc::new(DeliveryBoundary::handoff(kind))),
            Slot::ModerationPublicationHandoff => Backends::new()
                .with_moderation_publication_handoff(Arc::new(DeliveryBoundary::handoff(kind))),
            _ => unreachable!(),
        };
        let broker = start_native_signer_server(catalog.clone(), backends);
        let dependencies =
            resolve(&catalog, &broker.policy).expect("resolve moderation handoff proxy");
        {
            let boundary = match slot {
                Slot::ModerationSettlementHandoff => dependencies
                    .sorafs_moderation_settlement_handoff
                    .as_ref()
                    .expect("resolved settlement handoff"),
                Slot::ModerationPublicationHandoff => dependencies
                    .sorafs_moderation_publication_handoff
                    .as_ref()
                    .expect("resolved publication handoff"),
                _ => unreachable!(),
            };
            let qualification =
                moderation::ModerationRuntimeProviderV1::qualification(boundary.as_ref())
                    .expect("qualify moderation handoff proxy");
            assert_eq!(qualification.revision(), 7);
            assert_eq!(qualification.policy_digest(), TEST_POLICY_DIGEST);
            let request = make_handoff_request(kind);
            assert_eq!(
                moderation_runtime::ModerationDurableHandoffBoundaryV1::deliver_once(
                    boundary.as_ref(),
                    &request,
                ),
                Ok(HandoffOutcome::Delivered)
            );
            assert_eq!(
                moderation_runtime::ModerationDurableHandoffBoundaryV1::deliver_once(
                    boundary.as_ref(),
                    &request,
                ),
                Ok(HandoffOutcome::AlreadyDelivered)
            );
        }
        drop(dependencies);
        broker.stop("moderation handoff");
    }

    let panel_catalog = delivery_catalog(Slot::ModerationPanelNotification);
    let broker = start_native_signer_server(
        panel_catalog.clone(),
        Backends::new().with_moderation_panel_notification(Arc::new(DeliveryBoundary::panel())),
    );
    let dependencies =
        resolve(&panel_catalog, &broker.policy).expect("resolve panel-notification proxy");
    {
        let boundary = dependencies
            .sorafs_moderation_panel_notification
            .as_ref()
            .expect("resolved panel-notification boundary");
        let request = make_panel_request();
        let first = moderation_runtime::ModerationDurablePanelNotificationBoundaryV1::deliver_once(
            boundary.as_ref(),
            &request,
        )
        .expect("deliver brokered panel notification");
        let second =
            moderation_runtime::ModerationDurablePanelNotificationBoundaryV1::deliver_once(
                boundary.as_ref(),
                &request,
            )
            .expect("replay brokered panel notification");
        assert_eq!(first, second);
        assert_eq!(first.notification_id, request.notification.notification_id);
    }
    drop(dependencies);
    broker.stop("panel notification");

    let handoff_catalog = delivery_catalog(Slot::ModerationSettlementHandoff);
    let broker = start_native_signer_server(
        handoff_catalog.clone(),
        Backends::new().with_moderation_settlement_handoff(Arc::new(
            DeliveryBoundary::handoff(Kind::Settlement).with_mode(DeliveryMode::DriftAfterDelivery),
        )),
    );
    let dependencies = resolve(&handoff_catalog, &broker.policy)
        .expect("resolve drifting moderation handoff proxy");
    {
        let boundary = dependencies
            .sorafs_moderation_settlement_handoff
            .as_ref()
            .expect("resolved drifting settlement handoff");
        assert_eq!(
            moderation_runtime::ModerationDurableHandoffBoundaryV1::deliver_once(
                boundary.as_ref(),
                &make_handoff_request(Kind::Settlement),
            ),
            Err(HandoffFailure::Ambiguous)
        );
        assert_eq!(
            moderation::ModerationRuntimeProviderV1::qualification(boundary.as_ref()),
            Err(ReadinessError::Unavailable),
            "post-delivery qualification drift poisons the session"
        );
    }
    drop(dependencies);
    broker.stop("drifting handoff");

    let broker = start_native_signer_server(
        panel_catalog.clone(),
        Backends::new().with_moderation_panel_notification(Arc::new(
            DeliveryBoundary::panel().with_mode(DeliveryMode::InvalidReceipt),
        )),
    );
    let dependencies =
        resolve(&panel_catalog, &broker.policy).expect("resolve invalid-receipt panel proxy");
    {
        let boundary = dependencies
            .sorafs_moderation_panel_notification
            .as_ref()
            .expect("resolved invalid-receipt panel boundary");
        assert_eq!(
            moderation_runtime::ModerationDurablePanelNotificationBoundaryV1::deliver_once(
                boundary.as_ref(),
                &make_panel_request(),
            ),
            Err(PanelFailure::Ambiguous)
        );
        assert_eq!(
            moderation::ModerationRuntimeProviderV1::qualification(boundary.as_ref()),
            Err(ReadinessError::Unavailable),
            "a substituted panel receipt poisons the session"
        );
    }
    drop(dependencies);
    broker.stop("invalid-receipt panel");
}

#[test]
fn handshake_rejects_catalog_nonce_session_binding_metadata_and_transcript_confusion() {
    binding_case(
        make_handshake_request(
            "test-chain",
            vec![checkpoint_binding(), signer_binding()],
            [0x42; 32],
        )
        .err(),
        format_args!("the requested catalog order is canonical"),
    );
    binding_case(
        make_handshake_request("test-chain", vec![signer_binding()], [0; 32]).err(),
        format_args!("a zero nonce cannot bind a fresh session"),
    );
    let request = make_handshake_request(
        "test-chain",
        vec![signer_binding(), checkpoint_binding()],
        [0x42; 32],
    )
    .expect("build handshake");
    let response = handshake_response(&request);
    validate_handshake_response(&request, &response).expect("validate exact handshake");

    for mutation in 0..8 {
        let mut confused = response.clone();
        match mutation {
            0 => confused.chain_id.push('x'),
            1 => confused.requested_catalog.swap(0, 1),
            2 => confused.client_nonce[0] ^= 1,
            3 => confused.session_id = [0; 32],
            4 => confused.observations.swap(0, 1),
            5 => confused.observations[0].binding.handle.push('x'),
            6 => confused.observations[0].metadata_digest[0] ^= 1,
            7 => confused.server_transcript_digest[0] ^= 1,
            _ => unreachable!(),
        }
        assert!(
            validate_handshake_response(&request, &confused).is_err(),
            "mutation {mutation} must fail"
        );
    }
}

#[test]
fn signing_payload_bound_matches_canonical_governance_ceiling() {
    assert_eq!(
        MAX_SIGNING_PAYLOAD_BYTES_V1,
        manifest::GOVERNANCE_DAG_SIGNING_PAYLOAD_MAX_BYTES_V1
    );
    assert!(
        MAX_SIGNING_PAYLOAD_BYTES_V1
            > manifest::reputation::signed::MAX_SIGNED_REPUTATION_SNAPSHOT_ENCODED_BYTES,
        "the signer must admit the largest bounded embedded envelope plus its Governance wrapper"
    );
    rejected((validate_signing_payload_len(0)).err());
    validate_signing_payload_len(manifest::SORAFS_GOVERNANCE_EXTERNAL_PAYLOAD_MAX_BYTES_V1)
        .expect("accept governance external payload ceiling");
    validate_signing_payload_len(MAX_SIGNING_PAYLOAD_BYTES_V1)
        .expect("accept exact signing payload ceiling");
    rejected((validate_signing_payload_len(MAX_SIGNING_PAYLOAD_BYTES_V1 + 1)).err());
}

#[test]
fn stream_token_and_potr_signers_reject_noncanonical_or_unbound_payloads() {
    let token_body = manifest::StreamTokenBodyV1 {
        token_id: "0123456789abcdef0123456789abcdef".to_owned(),
        manifest_cid: vec![0x21; 32],
        provider_id: [0x22; 32],
        profile_handle: "sorafs.sf1@1.0.0".to_owned(),
        max_streams: 4,
        ttl_epoch: 1_700_000_600,
        rate_limit_bytes: 8 * 1024 * 1024,
        issued_at: 1_700_000_000,
        requests_per_minute: 120,
        token_pk_version: 1,
    };
    let token_payload = token_body
        .signing_payload_bytes()
        .expect("encode canonical stream-token signing payload");
    validate_stream_token_signing_payload(&token_payload)
        .expect("accept canonical stream-token signing payload");
    rejected((validate_stream_token_signing_payload(b"arbitrary signing oracle input")).err());
    let mut trailing_token = token_payload.clone();
    trailing_token.push(0);
    assert!(validate_stream_token_signing_payload(&trailing_token).is_err());
    let mut invalid_token = token_body;
    invalid_token.max_streams = 0;
    rejected(
        (validate_stream_token_signing_payload(
            &invalid_token
                .signing_payload_bytes()
                .expect("encode structurally invalid stream-token body"),
        ))
        .err(),
    );

    let mut receipt = manifest::PotrReceiptV1 {
        version: manifest::POTR_RECEIPT_VERSION_V1,
        manifest_digest: [0x31; 32],
        provider_id: [0x32; 32],
        tier: manifest::ProofStreamTier::Hot,
        deadline_ms: 90_000,
        latency_ms: 42_000,
        status: manifest::PotrStatus::Success,
        requested_at_ms: 1_700_000_000_000,
        responded_at_ms: 1_700_000_042_000,
        recorded_at_ms: 1_700_000_042_100,
        range_start: 0,
        range_end: 1_048_575,
        request_id: Some([0x33; 16]),
        trace_id: Some([0x34; 16]),
        note: Some("ok".to_owned()),
        gateway_signature: None,
        provider_signature: None,
    };
    let potr_payload = receipt
        .signing_payload_bytes()
        .expect("encode canonical unsigned PoTR receipt");
    validate_potr_signing_payload(&potr_payload, receipt.provider_id)
        .expect("accept canonical PoTR signing payload");
    binding_case(
        validate_potr_signing_payload(&potr_payload, [0xFF; 32]).err(),
        format_args!("the PoTR preimage remains pinned to the configured provider policy"),
    );
    rejected((validate_potr_signing_payload(b"arbitrary signing oracle input", [0x32; 32])).err());
    let mut trailing_potr = potr_payload;
    trailing_potr.push(0);
    assert!(validate_potr_signing_payload(&trailing_potr, [0x32; 32]).is_err());

    receipt.gateway_signature = Some(manifest::PotrSignatureV1 {
        algorithm: manifest::PotrSignatureAlgorithm::Ed25519,
        public_key: vec![0x41; 32],
        signature: vec![0x42; 64],
    });
    let mut signed_field_payload = manifest::POTR_RECEIPT_SIGNATURE_DOMAIN_V1.to_vec();
    signed_field_payload.extend_from_slice(
        &norito::to_bytes(&receipt).expect("encode receipt with a populated signature"),
    );
    rejected_case(
        validate_potr_signing_payload(&signed_field_payload, [0x32; 32]).err(),
        format_args!("the external signer accepts only the canonical unsigned receipt"),
    );
}

#[test]
fn stream_token_signer_binding_and_qualification_frames_are_exact() {
    let binding = stream_token_signer_binding();
    accept_binding(&binding);

    for mutate in [
        |binding: &mut Binding| binding.revision = None,
        |binding: &mut Binding| binding.revision = Some(0),
        |binding: &mut Binding| binding.policy_digest = None,
        |binding: &mut Binding| binding.policy_digest = Some([0; 32]),
    ] {
        let mut invalid = binding.clone();
        mutate(&mut invalid);
        binding_err((validate_wire_binding(&invalid)).err());
    }

    let request = validated_test_operation(
        binding,
        OPERATION_QUALIFY_V1,
        canonical_unit(MAX_OPERATION_FRAME_BYTES_V1),
    );
    let exact = encode_canonical(
        &qualification_result(7, TEST_POLICY_DIGEST),
        MAX_OPERATION_FRAME_BYTES_V1,
    )
    .expect("encode exact qualification");
    accept_result(&request, STATUS_OK_V1, &exact);
    let substituted = encode_canonical(
        &qualification_result(8, TEST_POLICY_DIGEST),
        MAX_OPERATION_FRAME_BYTES_V1,
    )
    .expect("encode substituted qualification");
    protocol_err((validate_operation_result(&request, STATUS_OK_V1, &substituted)).err());
}

#[test]
fn stream_token_server_observation_rejects_drift_and_test_markers() {
    struct SignerProbe {
        handle: &'static str,
        drift: bool,
        calls: AtomicU64,
    }

    impl torii::sorafs::StreamTokenRuntimeSigner for SignerProbe {
        fn handle(&self) -> &str {
            self.handle
        }

        fn public_key(&self) -> [u8; 32] {
            TEST_SIGNER_KEY
        }

        fn qualification(
            &self,
        ) -> Result<
            torii::sorafs::StreamTokenRuntimeSignerQualificationV1,
            torii::sorafs::StreamTokenRuntimeSignerProbeErrorV1,
        > {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(torii::sorafs::StreamTokenRuntimeSignerQualificationV1::new(
                if self.drift { 7 + call } else { 7 },
                TEST_POLICY_DIGEST,
            ))
        }

        fn sign(
            &self,
            _signing_payload: &[u8],
        ) -> Result<[u8; 64], torii::sorafs::StreamTokenSigningError> {
            Err(torii::sorafs::StreamTokenSigningError::Refused)
        }
    }

    let binding = stream_token_signer_binding();
    let exact = Arc::new(SignerProbe {
        handle: "pkcs11:prod/sorafs/stream-token/primary",
        drift: false,
        calls: AtomicU64::new(0),
    });
    let backends = Backends::new().with_stream_token_signer(exact.clone());
    make_server_observation(&binding, &backends).expect("observe exact stream-token signer twice");
    assert_eq!(exact.calls.load(Ordering::SeqCst), 2);

    for provider in [
        SignerProbe {
            handle: "pkcs11:prod/sorafs/stream-token/primary",
            drift: true,
            calls: AtomicU64::new(0),
        },
        SignerProbe {
            handle: "pkcs11:test/sorafs/stream-token",
            drift: false,
            calls: AtomicU64::new(0),
        },
    ] {
        let backends = Backends::new().with_stream_token_signer(Arc::new(provider));
        assert!(matches!(
            make_server_observation(&binding, &backends),
            Err(ServerError::BindingMismatch)
        ));
    }
}

#[test]
fn moderation_quarantine_server_binds_key_identity_and_revalidates_operations() {
    let catalog = moderation_catalog();
    assert_state_error(&catalog, Backends::new(), ServerError::BackendSetMismatch);
    for backend in [
        KeyWrapper::exact().with_handle("kms://moderation/quarantine-wrapper-substitute"),
        KeyWrapper::exact().with_revision(8),
        KeyWrapper::exact().with_active_key_id("file:/tmp/plaintext-test-key"),
    ] {
        assert_state_error(
            &catalog,
            Backends::new().with_moderation_quarantine_key_wrapper(Arc::new(backend)),
            ServerError::BindingMismatch,
        );
    }

    let state = moderation_state(Arc::new(KeyWrapper::exact()));
    assert_eq!(
        state.observations[0]
            .moderation_quarantine_active_key_id
            .as_deref(),
        Some(TEST_MODERATION_KEY_ID)
    );
    let qualification = OperationFixture::bind(
        &state,
        TEST_SESSION_ID,
        OPERATION_QUALIFY_V1,
        MAX_OPERATION_FRAME_BYTES_V1,
        "moderation qualification",
    )
    .dispatch(1, &())
    .1;
    assert_eq!(
        decode_canonical::<QualificationResultWireV1>(
            &qualification,
            MAX_OPERATION_FRAME_BYTES_V1,
        )
        .expect("decode moderation qualification"),
        qualification_result(7, TEST_POLICY_DIGEST)
    );

    let dek = MODERATION_TEST_DEK;
    let wrap = OperationFixture::bind(
        &state,
        TEST_SESSION_ID,
        MOD_WRAP,
        MOD_BYTES,
        "moderation wrap",
    );
    let (_, wrapped) = wrap.dispatch(2, &wrap_request());
    let mut wrapped = wrap.decode::<ModerationQuarantineWrapDekResultWireV1>(&wrapped);
    let wrapped = std::mem::take(&mut wrapped.wrapped_dek);
    assert_eq!(wrapped.len(), 64);

    let unwrap = OperationFixture::bind(
        &state,
        TEST_SESSION_ID,
        MOD_UNWRAP,
        MOD_BYTES,
        "moderation unwrap",
    );
    let (_, unwrapped) = unwrap.dispatch(3, &unwrap_request(wrapped));
    assert_eq!(
        unwrap
            .decode::<ModerationQuarantineUnwrapDekResultWireV1>(&unwrapped)
            .dek,
        dek
    );

    let mut zero_context = wrap_request();
    zero_context.context_digest = [0; 32];
    wrap.assert_invalid(4, &zero_context, BrokerError::Rejected);

    unwrap.assert_invalid(
        5,
        &unwrap_request(vec![
            0xAA;
            MAX_MODERATION_QUARANTINE_WRAPPED_DEK_BYTES_V1 + 1
        ]),
        BrokerError::Rejected,
    );

    let drifting = moderation_state(Arc::new(KeyWrapper::exact().with_post_wrap_drift()));
    ambiguous_err((dispatch_test_operation(&drifting, 6, MOD_WRAP, wrap_payload())).err());

    let case = "moderation_quarantine_server_rejects_malformed_inputs_and_unwrap_drift";
    let context_digest = MODERATION_TEST_CONTEXT_DIGEST;

    let mut zero_dek = wrap_request();
    zero_dek.dek = [0; 32];
    wrap.assert_invalid(1, &zero_dek, BrokerError::Rejected);

    for key_id in [
        String::new(),
        " kms:key".to_owned(),
        "file:/tmp/key".to_owned(),
        "kms:key\n".to_owned(),
        format!(
            "kms:{}",
            "x".repeat(MAX_MODERATION_QUARANTINE_KEY_ID_BYTES_V1)
        ),
    ] {
        let mut request = unwrap_request(vec![1]);
        request.key_id = key_id;
        unwrap.assert_invalid(2, &request, BrokerError::Rejected);
    }

    unwrap.assert_invalid(3, &unwrap_request(Vec::new()), BrokerError::Rejected);

    let maximum_wrapped = unwrap.validated(
        4,
        &unwrap_request(vec![0xAA; MAX_MODERATION_QUARANTINE_WRAPPED_DEK_BYTES_V1]),
    );
    let frame = encode_frame(
        REQUEST_FRAME,
        &maximum_wrapped,
        MAX_MODERATION_QUARANTINE_FRAME_BYTES_V1,
    )
    .expect("maximum moderation request fits its frame ceiling");
    assert!(
        frame.len() <= MAX_MODERATION_QUARANTINE_FRAME_BYTES_V1,
        "{case}"
    );
    assert_eq!(
        decode_operation_frame::<Operation>(&frame, REQUEST_FRAME, MOD_UNWRAP,)
            .expect("decode maximum moderation request frame"),
        maximum_wrapped
    );
    rejected_case(
        dispatch_test_operation(&state, 4, MOD_UNWRAP, maximum_wrapped.payload.clone()).err(),
        format_args!("the maximum payload reaches the backend before semantic rejection"),
    );

    let mut wrapped = context_digest.to_vec();
    wrapped.extend(
        dek.iter()
            .zip(context_digest)
            .map(|(plain, context)| plain ^ context),
    );
    let unwrap_payload = || {
        encode_canonical(&unwrap_request(wrapped.clone()), MOD_BYTES).expect("encode valid unwrap")
    };

    let zero_output = moderation_state(Arc::new(KeyWrapper::exact().with_zero_unwrap_output()));
    rejected((dispatch_test_operation(&zero_output, 5, MOD_UNWRAP, unwrap_payload())).err());

    let drifting = moderation_state(Arc::new(KeyWrapper::exact().with_post_unwrap_drift()));
    stale_err((dispatch_test_operation(&drifting, 6, MOD_UNWRAP, unwrap_payload())).err());

    for (failure, expected) in [
        (
            node::ModerationQuarantineKeyOperationErrorV1::Unavailable,
            BrokerError::Unavailable,
        ),
        (
            node::ModerationQuarantineKeyOperationErrorV1::Rejected,
            BrokerError::Rejected,
        ),
        (
            node::ModerationQuarantineKeyOperationErrorV1::StaleOrRevoked,
            BrokerError::StaleOrRevoked,
        ),
        (
            node::ModerationQuarantineKeyOperationErrorV1::Ambiguous,
            BrokerError::Ambiguous,
        ),
    ] {
        let failing = moderation_state(Arc::new(KeyWrapper::exact().with_wrap_failure(failure)));
        assert_eq!(
            dispatch_test_operation(&failing, 7, MOD_WRAP, wrap_payload(),),
            Err(expected)
        );
    }

    let invalid_ambiguous_unwrap = moderation_state(Arc::new(
        KeyWrapper::exact()
            .with_unwrap_failure(node::ModerationQuarantineKeyOperationErrorV1::Ambiguous),
    ));
    unavailable_case(
        dispatch_test_operation(&invalid_ambiguous_unwrap, 8, MOD_UNWRAP, unwrap_payload()).err(),
        format_args!("read-only unwrap uncertainty is never represented as ambiguous"),
    );
}

#[test]
fn moderation_quarantine_broker_debug_output_redacts_key_material() {
    assert_known_operations(
        &[MOD_WRAP, MOD_UNWRAP, OPERATION_QUALIFY_V1],
        MAX_MODERATION_QUARANTINE_FRAME_BYTES_V1,
    );
    let wire = ModerationQuarantineWrapDekRequestWireV1 {
        context_digest: [0x31; 32],
        dek: [222; 32],
    };
    let request = OperationFixture::new(TEST_SESSION_ID, moderation_binding(), [0xA7; 32])
        .request(
            1,
            MOD_WRAP,
            encode_canonical(&wire, MOD_BYTES).expect("encode redaction test request"),
        )
        .expect("build redaction test request");
    let result = ModerationQuarantineUnwrapDekResultWireV1 { dek: [222; 32] };

    for rendered in [
        format!("{wire:?}"),
        format!("{request:?}"),
        format!("{result:?}"),
    ] {
        assert!(
            !rendered.contains("222"),
            "debug output must not expose raw DEK bytes: {rendered}",
        );
    }
}

#[test]
fn soracloud_hf_inference_broker_is_bounded_and_redacts_payloads() {
    assert_eq!(
        operation_frame_limit(OPERATION_SORACLOUD_HF_AUTHENTICATED_INFERENCE_V1),
        MAX_SORACLOUD_HF_INFERENCE_FRAME_BYTES_V1
    );
    assert_eq!(
        operation_decode_policy(OPERATION_SORACLOUD_HF_AUTHENTICATED_INFERENCE_V1),
        SORACLOUD_HF_DECODE_POLICY_V1
    );

    let request_wire = SoracloudHfAuthenticatedInferenceRequestWireV1 {
        url: "https://router.huggingface.co/models/example?private-query-value".to_owned(),
        content_type: "application/json".to_owned(),
        accept: Some("application/json".to_owned()),
        body: b"private-hf-model-input".to_vec(),
        maximum_response_bytes: 1024,
    };
    let request = validated_test_operation(
        plain_runtime_binding(
            Slot::SoracloudHfInferenceCredentialProvider,
            "kms://soracloud/hf-inference-primary",
        ),
        OPERATION_SORACLOUD_HF_AUTHENTICATED_INFERENCE_V1,
        encode_canonical(&request_wire, MAX_SORACLOUD_HF_INFERENCE_FRAME_BYTES_V1)
            .expect("encode bounded HF inference request"),
    );
    let response_wire = SoracloudHfAuthenticatedInferenceResponseWireV1 {
        status: 200,
        content_type: Some("application/json".to_owned()),
        content_encoding: None,
        body: b"private-hf-model-output".to_vec(),
    };
    let response = operation_response(
        &request,
        STATUS_OK_V1,
        encode_canonical(&response_wire, MAX_SORACLOUD_HF_INFERENCE_FRAME_BYTES_V1)
            .expect("encode bounded HF inference response"),
    );
    accept_response(&request, &response);

    for rendered in [
        format!("{request_wire:?}"),
        format!("{request:?}"),
        format!("{response_wire:?}"),
        format!("{response:?}"),
    ] {
        assert!(!rendered.contains("private-hf-model-input"));
        assert!(!rendered.contains("private-hf-model-output"));
        assert!(!rendered.contains("private-query-value"));
    }
}

#[test]
fn reputation_retention_slot_is_exact_bounded_and_backend_symmetric() {
    let catalog = retention_catalog();
    assert_state_error(&catalog, Backends::new(), ServerError::BackendSetMismatch);
    assert_state_error(
        &Bindings::empty_for_test("server-test-chain"),
        Backends::new().with_reputation_finalized_archive_retention_authority(Arc::new(
            RetentionAuthority::exact(),
        )),
        ServerError::BackendSetMismatch,
    );

    for backend in [
        RetentionAuthority {
            handle: "sealed://sorafs/reputation/retention-substitute".to_owned(),
            ..RetentionAuthority::exact()
        },
        RetentionAuthority {
            revision: 8,
            ..RetentionAuthority::exact()
        },
        RetentionAuthority {
            policy_digest: [0x72; 32],
            ..RetentionAuthority::exact()
        },
    ] {
        assert_state_error(
            &catalog,
            Backends::new()
                .with_reputation_finalized_archive_retention_authority(Arc::new(backend)),
            ServerError::BindingMismatch,
        );
    }

    let state = prepared_state(
        &catalog,
        Backends::new().with_reputation_finalized_archive_retention_authority(Arc::new(
            RetentionAuthority::exact(),
        )),
    );
    let binding = state.catalog[0].clone();
    accept_binding(&binding);
    let encoded = encode_canonical(&binding, MAX_HANDSHAKE_FRAME_BYTES_V1)
        .expect("encode reputation retention binding");
    assert_eq!(
        decode_canonical::<Binding>(&encoded, MAX_HANDSHAKE_FRAME_BYTES_V1)
            .expect("decode reputation retention binding"),
        binding
    );
    assert_known_operations(
        &[
            OPERATION_REPUTATION_RETENTION_LOAD_V1,
            OPERATION_REPUTATION_RETENTION_COMPARE_AND_SWAP_V1,
        ],
        MAX_REPUTATION_RETENTION_FRAME_BYTES_V1,
    );

    let operations = OperationFixture::for_state(&state, TEST_SESSION_ID);
    let request = operations
        .canonical(
            1,
            OPERATION_REPUTATION_RETENTION_LOAD_V1,
            &ReputationRetentionLoadRequestWireV1 {
                chain_id: "wrong-chain".to_owned(),
            },
            MAX_REPUTATION_RETENTION_FRAME_BYTES_V1,
            "encode wrong-chain retention load",
        )
        .expect("build wrong-chain retention request");
    binding_err((dispatch_server_operation(&state, &request)).err());

    for next_record in [
        Vec::new(),
        vec![0xA5; MAX_REPUTATION_RETENTION_APPROVAL_BYTES_V1 + 1],
        vec![1, 2, 3, 0],
    ] {
        let request = operations
            .canonical(
                2,
                OPERATION_REPUTATION_RETENTION_COMPARE_AND_SWAP_V1,
                &ReputationRetentionCompareAndSwapRequestWireV1 {
                    chain_id: "server-test-chain".to_owned(),
                    expected_revision: None,
                    next_record,
                },
                MAX_REPUTATION_RETENTION_FRAME_BYTES_V1,
                "encode invalid retention CAS",
            )
            .expect("build invalid retention CAS");
        rejected((validate_operation_request(&request)).err());
    }

    let mut oversized_prelude = Vec::new();
    oversized_prelude.extend_from_slice(&binding.slot.to_be_bytes());
    oversized_prelude
        .extend_from_slice(&OPERATION_REPUTATION_RETENTION_COMPARE_AND_SWAP_V1.to_be_bytes());
    oversized_prelude.extend_from_slice(
        &u32::try_from(MAX_REPUTATION_RETENTION_FRAME_BYTES_V1 + 1)
            .expect("reputation retention frame ceiling fits u32")
            .to_be_bytes(),
    );
    protocol_case(
        read_operation_request_frame(&mut Cursor::new(oversized_prelude)).err(),
        format_args!("the 64 KiB record envelope is bounded before frame allocation"),
    );
}

#[test]
fn governance_checkpoint_server_requires_exact_backend_identity_and_policy() {
    let catalog = checkpoint_catalog();
    assert_state_error(&catalog, Backends::new(), ServerError::BackendSetMismatch);

    for backend in [
        CheckpointStore::new(
            "sealed://governance/runtime-broker-checkpoint-substitute",
            7,
        ),
        CheckpointStore::new(TEST_CHECKPOINT_HANDLE, 8),
        CheckpointStore::new(TEST_CHECKPOINT_HANDLE, 7).with_policy_digest([0x72; 32]),
    ] {
        assert_state_error(
            &catalog,
            Backends::new().with_governance_dag_checkpoint_store(Arc::new(backend)),
            ServerError::BindingMismatch,
        );
    }

    prepared_state(
        &catalog,
        Backends::new().with_governance_dag_checkpoint_store(Arc::new(CheckpointStore::new(
            TEST_CHECKPOINT_HANDLE,
            7,
        ))),
    );
}

#[test]
fn governance_checkpoint_slot_wire_mapping_roundtrips_replay_state() {
    use node::GovernanceDagSealedStateSlot as Slot;

    for (slot, wire) in [
        (Slot::Checkpoint, 1),
        (Slot::PublishIntent, 2),
        (Slot::ProducerCheckpoint, 3),
        (Slot::ProducerPublishIntent, 4),
        (Slot::IpfsRequestReplay, 5),
        (Slot::SignedHeadRequestReplay, 6),
    ] {
        assert_eq!(sealed_slot_to_wire(slot), wire);
        assert_eq!(sealed_slot_from_wire(wire), Ok(slot));
    }
    protocol_err((sealed_slot_from_wire(0)).err());
    protocol_err((sealed_slot_from_wire(7)).err());
    assert!(!sealed_slot_is_transient(Slot::IpfsRequestReplay));
    assert!(!sealed_slot_is_transient(Slot::SignedHeadRequestReplay));
}

#[test]
fn governance_checkpoint_broker_enforces_monotonic_cas_and_transient_delete() {
    use node::{
        GovernanceDagSealedCheckpointStore as _, GovernanceDagSealedStateRecord,
        GovernanceDagSealedStateSlot as Slot,
    };

    let durable = GovernanceDagSealedStateRecord::new(Slot::Checkpoint, 3, vec![0x31]);
    let intent = GovernanceDagSealedStateRecord::new(Slot::PublishIntent, 5, vec![0x51]);
    let store = Arc::new(
        CheckpointStore::new(TEST_CHECKPOINT_HANDLE, 7)
            .with_record(Slot::Checkpoint, durable.clone())
            .with_record(Slot::PublishIntent, intent.clone()),
    );
    let state = checkpoint_state(store.clone());
    let operations = CheckpointOperations(&state);
    let mut request_id = 1_u64;

    for next in [
        GovernanceDagSealedStateRecord::new(Slot::Checkpoint, 2, vec![0x22]),
        GovernanceDagSealedStateRecord::new(Slot::Checkpoint, 3, vec![0x33]),
    ] {
        rejected(
            (operations.compare_and_swap(
                request_id,
                Slot::Checkpoint,
                Some(durable.revision),
                &next,
            ))
            .err(),
        );
        request_id += 1;
    }
    assert_eq!(
        store.compare_and_swap_calls.load(Ordering::Acquire),
        0,
        "a permissive backend must never see durable generation rollback"
    );

    let successor = GovernanceDagSealedStateRecord::new(Slot::Checkpoint, 4, vec![0x44]);
    conflict_err(
        (operations.compare_and_swap(request_id, Slot::Checkpoint, Some([0x99; 32]), &successor))
            .err(),
    );
    request_id += 1;
    assert_eq!(
        store.compare_and_swap_calls.load(Ordering::Acquire),
        0,
        "an exact-CAS mismatch must be rejected before the backend mutation"
    );

    operations
        .compare_and_swap(
            request_id,
            Slot::Checkpoint,
            Some(durable.revision),
            &successor,
        )
        .expect("strict durable successor must commit");
    request_id += 1;
    assert_eq!(
        store
            .load(Slot::Checkpoint)
            .expect("load durable checkpoint"),
        Some(successor)
    );

    rejected((operations.delete(request_id, Slot::Checkpoint, durable.revision)).err());
    request_id += 1;
    assert_eq!(
        store.delete_calls.load(Ordering::Acquire),
        0,
        "durable checkpoint slots are not deletable"
    );

    let intent_rollback = GovernanceDagSealedStateRecord::new(Slot::PublishIntent, 4, vec![0x42]);
    rejected(
        (operations.compare_and_swap(
            request_id,
            Slot::PublishIntent,
            Some(intent.revision),
            &intent_rollback,
        ))
        .err(),
    );
    request_id += 1;

    let intent_successor = GovernanceDagSealedStateRecord::new(Slot::PublishIntent, 5, vec![0x52]);
    operations
        .compare_and_swap(
            request_id,
            Slot::PublishIntent,
            Some(intent.revision),
            &intent_successor,
        )
        .expect("an active intent may advance at the same generation");
    request_id += 1;

    conflict_err((operations.delete(request_id, Slot::PublishIntent, intent.revision)).err());
    request_id += 1;
    assert_eq!(
        store.delete_calls.load(Ordering::Acquire),
        0,
        "a stale transient revision must not reach a permissive backend"
    );

    operations
        .delete(request_id, Slot::PublishIntent, intent_successor.revision)
        .expect("delete exact active intent");
    assert_eq!(
        store
            .load(Slot::PublishIntent)
            .expect("load deleted intent"),
        None
    );
}

#[test]
fn governance_checkpoint_broker_rejects_empty_state_and_post_mutation_drift() {
    use node::{GovernanceDagSealedStateRecord, GovernanceDagSealedStateSlot as Slot};

    let write_store = Arc::new(CheckpointStore::new(TEST_CHECKPOINT_HANDLE, 7));
    let write_state = checkpoint_state(write_store.clone());
    let write_operations = CheckpointOperations(&write_state);
    let empty = GovernanceDagSealedStateRecord::new(Slot::ProducerPublishIntent, 1, Vec::new());
    rejected(
        (write_operations.compare_and_swap(1, Slot::ProducerPublishIntent, None, &empty)).err(),
    );
    assert_eq!(
        write_store.compare_and_swap_calls.load(Ordering::Acquire),
        0,
        "empty sealed records must be rejected before the backend"
    );
    let producer_intent_limit =
        node::governance_dag_sealed_state_payload_max_bytes_v1(Slot::ProducerPublishIntent);
    let exact_payload = vec![0xA5; producer_intent_limit];
    let exact = GovernanceDagSealedStateRecord::new(Slot::ProducerPublishIntent, 1, exact_payload);
    validate_sealed_record_fields(
        Slot::ProducerPublishIntent,
        exact.generation,
        exact.revision,
        &exact.payload,
    )
    .expect("the exact producer-intent ceiling is canonical");
    let oversized = GovernanceDagSealedStateRecord::new(
        Slot::ProducerPublishIntent,
        1,
        vec![0xA5; producer_intent_limit + 1],
    );
    rejected(
        (validate_sealed_record_fields(
            Slot::ProducerPublishIntent,
            oversized.generation,
            oversized.revision,
            &oversized.payload,
        ))
        .err(),
    );
    rejected(
        (write_operations.compare_and_swap(2, Slot::ProducerPublishIntent, None, &oversized)).err(),
    );
    assert_eq!(
        write_store.compare_and_swap_calls.load(Ordering::Acquire),
        0,
        "producer intent limit + 1 must fail before backend allocation or mutation"
    );

    let empty_store = Arc::new(
        CheckpointStore::new(TEST_CHECKPOINT_HANDLE, 7)
            .with_record(Slot::ProducerPublishIntent, empty),
    );
    let empty_state = checkpoint_state(empty_store);
    protocol_err((CheckpointOperations(&empty_state).load(1, Slot::ProducerPublishIntent)).err());

    let store = Arc::new(
        CheckpointStore::new(TEST_CHECKPOINT_HANDLE, 7).with_post_compare_and_swap_drift(),
    );
    let state = checkpoint_state(store.clone());
    let operations = CheckpointOperations(&state);
    let next = GovernanceDagSealedStateRecord::new(Slot::ProducerCheckpoint, 1, vec![0xA1]);
    ambiguous_case(
        operations
            .compare_and_swap(1, Slot::ProducerCheckpoint, None, &next)
            .err(),
        format_args!("qualification drift after a mutation can never be reported as success"),
    );
    assert_eq!(
        store.compare_and_swap_calls.load(Ordering::Acquire),
        1,
        "an ambiguous mutation is not replayed"
    );
    stale_err((operations.load(2, Slot::ProducerCheckpoint)).err());
}

#[test]
fn pop_acme_and_compliance_bindings_are_exact_and_drift_checked() {
    let pop = pop_binding();
    let acme = plain_runtime_binding(Slot::GatewayAcmeClient, TEST_ACME_HANDLE);
    let compliance =
        plain_runtime_binding(Slot::GatewayComplianceFeedTransport, TEST_COMPLIANCE_HANDLE);
    for binding in [&pop, &acme, &compliance] {
        accept_binding(binding);
        accept_observation(binding, &observation(binding));
    }
    pop_runtime_bindings_from_wire(&pop).expect("reconstruct exact public PoP binding");

    let backends = Backends::new()
        .with_pop_credential_provider_registry(Arc::new(PopRegistry {
            revision: AtomicU64::new(7),
            drift_on_probe: false,
        }))
        .with_gateway_acme_client(Arc::new(GatewayProbe {
            revision: AtomicU64::new(7),
            drift_on_probe: false,
        }))
        .with_gateway_compliance_feed_transport(Arc::new(GatewayProbe {
            revision: AtomicU64::new(7),
            drift_on_probe: false,
        }));
    validate_exact_backend_set(&[pop.clone(), acme.clone(), compliance.clone()], &backends)
        .expect("accept exact gateway/PoP backend set");
    for binding in [&pop, &acme, &compliance] {
        make_server_observation(binding, &backends).expect("stable exact backend qualifies twice");
    }

    let mut substituted_pop = pop.clone();
    substituted_pop
        .pop_credential_runtime_binding
        .as_mut()
        .expect("PoP exact metadata")
        .issuer_id
        .push('\n');
    binding_err((validate_wire_binding(&substituted_pop)).err());
    let mut missing_enrollment_key_digest = pop.clone();
    missing_enrollment_key_digest
        .pop_credential_runtime_binding
        .as_mut()
        .expect("PoP exact metadata")
        .enrollment_recipient_public_key_digest = [0; 32];
    binding_err((validate_wire_binding(&missing_enrollment_key_digest)).err());
    let mut confused_acme = acme.clone();
    confused_acme.pop_credential_runtime_binding = pop.pop_credential_runtime_binding.clone();
    binding_err((validate_wire_binding(&confused_acme)).err());

    for (binding, backends) in [
        (
            pop.clone(),
            Backends::new().with_pop_credential_provider_registry(Arc::new(PopRegistry {
                revision: AtomicU64::new(7),
                drift_on_probe: true,
            })),
        ),
        (
            acme.clone(),
            Backends::new().with_gateway_acme_client(Arc::new(GatewayProbe {
                revision: AtomicU64::new(7),
                drift_on_probe: true,
            })),
        ),
        (
            compliance.clone(),
            Backends::new().with_gateway_compliance_feed_transport(Arc::new(GatewayProbe {
                revision: AtomicU64::new(7),
                drift_on_probe: true,
            })),
        ),
    ] {
        server_case(
            make_server_observation(&binding, &backends).err(),
            ServerError::BindingMismatch,
        );
    }
}

#[test]
fn transparency_runtime_bindings_are_exact_and_drift_checked() {
    for (label, binding, exact, substituted, drifting) in [
        (
            "privacy_cycle_prf_binding_is_exact_and_drift_checked",
            privacy_prf_binding(),
            Backends::new()
                .with_privacy_cycle_prf_provider(Arc::new(TransparencyProvider::prf(false))),
            None,
            Backends::new()
                .with_privacy_cycle_prf_provider(Arc::new(TransparencyProvider::prf(true))),
        ),
        (
            "privacy_release_anchor_binding_is_exact_and_drift_checked",
            release_anchor_binding(),
            Backends::new()
                .with_privacy_release_anchor(Arc::new(TransparencyProvider::anchor(false))),
            Some(
                Backends::new().with_privacy_release_anchor(Arc::new(
                    TransparencyProvider::substituted_anchor(),
                )),
            ),
            Backends::new()
                .with_privacy_release_anchor(Arc::new(TransparencyProvider::anchor(true))),
        ),
        (
            "transparency_leader_lease_binding_is_exact_and_drift_checked",
            leader_lease_binding(),
            Backends::new().with_transparency_leader_lease_provider(Arc::new(
                TransparencyProvider::lease(false),
            )),
            Some(
                Backends::new().with_transparency_leader_lease_provider(Arc::new(
                    TransparencyProvider::substituted_lease(),
                )),
            ),
            Backends::new().with_transparency_leader_lease_provider(Arc::new(
                TransparencyProvider::lease(true),
            )),
        ),
        (
            "fenced_privacy_publisher_binding_is_exact_and_drift_checked",
            privacy_publisher_binding(),
            Backends::new().with_fenced_privacy_publisher(Arc::new(PrivacyIo::exact())),
            Some(Backends::new().with_fenced_privacy_publisher(Arc::new(PrivacyIo::substituted()))),
            Backends::new().with_fenced_privacy_publisher(Arc::new(PrivacyIo::drifting())),
        ),
        (
            "fenced_privacy_head_reader_binding_is_exact_and_drift_checked",
            privacy_reader_binding(),
            Backends::new().with_fenced_privacy_head_reader(Arc::new(PrivacyIo::exact())),
            Some(
                Backends::new().with_fenced_privacy_head_reader(Arc::new(PrivacyIo::substituted())),
            ),
            Backends::new().with_fenced_privacy_head_reader(Arc::new(PrivacyIo::drifting())),
        ),
    ] {
        assert_exact_runtime(&binding, &exact, label);
        assert_auth_confusion(&binding);
        if let Some(substituted) = substituted {
            assert_binding_mismatch(&binding, &substituted);
        }
        assert_binding_mismatch(&binding, &drifting);
    }

    let reader = privacy_reader_binding();
    let publisher = privacy_publisher_binding();
    assert_ne!(reader.slot, publisher.slot);
    assert_eq!(reader.handle, publisher.handle);
    assert_eq!(reader.revision, publisher.revision);
    assert_eq!(reader.policy_digest, publisher.policy_digest);
}

#[test]
fn privacy_cycle_prf_operation_is_canonical_bounded_and_read_only() {
    const OPERATION: u16 = OPERATION_PRIVACY_CYCLE_PRF_DERIVE_V1;
    const LIMIT: usize = MAX_TRANSPARENCY_PRF_FRAME_BYTES_V1;
    assert_known_operations(&[OPERATION], LIMIT);

    let binding = privacy_prf_binding();
    let provider = Arc::new(TransparencyProvider::prf(false));
    let state = single_provider_state(
        "privacy-cycle-prf-test-chain",
        binding.clone(),
        Backends::new().with_privacy_cycle_prf_provider(provider.clone()),
        "qualify stable threshold-PRF provider",
    );
    let request_value = node::PrivacyCyclePrfRequestV1::new(
        [0x11; 32],
        [0x22; 32],
        [0x33; 32],
        [0x44; 32],
        node::PrivacyAggregateCycleWindow {
            cycle_start_unix: 1_000,
            cycle_end_unix: 2_000,
            due_at_unix: 2_000,
        },
    )
    .expect("canonical threshold-PRF request");
    let wire = PrivacyCyclePrfRequestWireV1::from_request(&request_value);
    wire.to_request()
        .expect("wire reconstructs the exact canonical request");
    let operation = OperationFixture::bind(&state, [0xA7; 32], OPERATION, LIMIT, "threshold PRF");
    let (request, result) = operation.dispatch(1, &wire);
    let output = operation.decode::<PrivacyCyclePrfOutputWireV1>(&result);
    assert_eq!(output.output, [0xD5; 32]);
    assert_eq!(provider.derive_calls.load(Ordering::SeqCst), 1);

    let mut noncanonical = wire;
    noncanonical.cycle_id[0] ^= 1;
    OperationFixture::bind(
        &state,
        [0xA8; 32],
        OPERATION,
        LIMIT,
        "noncanonical threshold PRF",
    )
    .assert_invalid(2, &noncanonical, BrokerError::Rejected);
    assert_eq!(
        provider.derive_calls.load(Ordering::SeqCst),
        1,
        "noncanonical requests fail before provider evaluation"
    );

    let zero_output = encode_canonical(&PrivacyCyclePrfOutputWireV1 { output: [0; 32] }, LIMIT)
        .expect("encode forbidden zero output");
    protocol_err((make_operation_response(&request, STATUS_OK_V1, zero_output)).err());
    let unit = canonical_unit(LIMIT);
    protocol_case(
        make_operation_response(&request, STATUS_AMBIGUOUS_V1, unit).err(),
        format_args!("read-only PRF derivation can never report an ambiguous mutation"),
    );
}

#[test]
fn privacy_release_anchor_operations_are_canonical_and_read_back_cas() {
    const HEAD: u16 = OPERATION_PRIVACY_RELEASE_ANCHOR_FINALIZED_HEAD_V1;
    const COMPARE: u16 = OPERATION_PRIVACY_RELEASE_ANCHOR_COMPARE_AND_SET_V1;
    const LIMIT: usize = MAX_PRIVACY_RELEASE_ANCHOR_FRAME_BYTES_V1;
    assert_known_operations(&[HEAD, COMPARE], LIMIT);

    let binding = release_anchor_binding();
    let provider = Arc::new(TransparencyProvider::anchor(false));
    let state = single_provider_state(
        "privacy-release-anchor-test-chain",
        binding.clone(),
        Backends::new().with_privacy_release_anchor(provider.clone()),
        "qualify stable finalized release anchor",
    );
    let query_id = [0x19; 32];
    let window = node::PrivacyAggregateCycleWindow {
        cycle_start_unix: 1_000,
        cycle_end_unix: 2_000,
        due_at_unix: 2_000,
    };
    let scope = node::TransparencyLeaderLeaseScopeV1::try_new(query_id, window, [0x29; 32])
        .expect("canonical release-anchor lease scope");
    let genesis = node::PrivacyReleaseAnchorHeadV1::genesis(query_id);
    let next = node::PrivacyReleaseAnchorHeadV1::try_from_parts(
        query_id,
        1,
        scope.cycle_id(),
        [0x39; 32],
        Some([0x49; 32]),
    )
    .expect("canonical direct successor");
    let lease_binding = node::TransparencyRuntimeProviderBindingV1::try_new(
        "sealed-cas://sorafs/transparency/leader-primary",
        9,
        [0x59; 32],
    )
    .expect("canonical leader-lease binding");
    let lease = node::TransparencyLeaderLeaseGrantV1::try_new(
        [0x69; 32],
        scope,
        1,
        2_000,
        3_000,
        lease_binding,
    )
    .expect("canonical leader-lease grant");

    let head_operation = OperationFixture::bind(&state, [0xB1; 32], HEAD, LIMIT, "finalized head");
    let (finalized_request, finalized_result) = head_operation.dispatch(
        1,
        &PrivacyReleaseAnchorFinalizedHeadRequestWireV1 { query_id },
    );
    let decoded = head_operation
        .decode::<PrivacyReleaseAnchorHeadWireV1>(&finalized_result)
        .to_head()
        .expect("reconstruct canonical finalized head");
    assert_eq!(decoded, genesis);

    let compare = PrivacyReleaseAnchorCompareAndSetRequestWireV1 {
        expected: PrivacyReleaseAnchorHeadWireV1::from_head(genesis),
        next: PrivacyReleaseAnchorHeadWireV1::from_head(next),
        lease: TransparencyLeaderLeaseGrantWireV1::from_grant(&lease),
    };
    let compare_operation =
        OperationFixture::bind(&state, [0xB2; 32], COMPARE, LIMIT, "release-anchor CAS");
    let (compare_request, compare_result) = compare_operation.dispatch(2, &compare);
    compare_operation.decode::<()>(&compare_result);
    assert_eq!(provider.compare_and_set_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        node::PrivacyReleaseAnchorV1::finalized_head(provider.as_ref(), query_id,)
            .expect("read back committed finalized head"),
        next
    );

    let mut noncanonical = compare.clone();
    noncanonical.next.sequence = 3;
    OperationFixture::bind(
        &state,
        [0xB3; 32],
        COMPARE,
        LIMIT,
        "noncanonical release-anchor CAS",
    )
    .assert_invalid(3, &noncanonical, BrokerError::Rejected);
    assert_eq!(
        provider.compare_and_set_calls.load(Ordering::SeqCst),
        1,
        "noncanonical requests fail before provider evaluation"
    );

    let no_readback = Arc::new(TransparencyProvider::anchor_without_readback());
    let no_readback_state = single_provider_state(
        "privacy-release-anchor-no-readback-test-chain",
        binding,
        Backends::new().with_privacy_release_anchor(no_readback.clone()),
        "qualify non-persisting test release anchor",
    );
    ambiguous_err((dispatch_server_operation(&no_readback_state, &compare_request)).err());
    assert_eq!(no_readback.compare_and_set_calls.load(Ordering::SeqCst), 1);

    let unit = canonical_unit(LIMIT);
    assert!(make_operation_response(&compare_request, STATUS_AMBIGUOUS_V1, unit.clone(),).is_ok());
    assert!(make_operation_response(&compare_request, STATUS_CONFLICT_V1, unit.clone()).is_ok());
    protocol_err((make_operation_response(&finalized_request, STATUS_AMBIGUOUS_V1, unit)).err());

    let zero_query = PrivacyReleaseAnchorFinalizedHeadRequestWireV1 { query_id: [0; 32] };
    rejected((validate_privacy_release_anchor_query(zero_query)).err());
}

#[test]
fn transparency_leader_lease_operations_are_canonical_fenced_and_bounded() {
    const ACQUIRE: u16 = OPERATION_TRANSPARENCY_LEADER_LEASE_ACQUIRE_V1;
    const RENEW: u16 = OPERATION_TRANSPARENCY_LEADER_LEASE_RENEW_V1;
    const RELEASE: u16 = OPERATION_TRANSPARENCY_LEADER_LEASE_RELEASE_V1;
    const LIMIT: usize = MAX_TRANSPARENCY_LEADER_LEASE_FRAME_BYTES_V1;
    assert_known_operations(&[ACQUIRE, RENEW, RELEASE], LIMIT);

    let binding = leader_lease_binding();
    let configured =
        transparency_runtime_binding_from_wire(&binding).expect("exact leader-lease binding");
    let provider = Arc::new(TransparencyProvider::lease(false));
    let state = single_provider_state(
        "transparency-leader-lease-test-chain",
        binding.clone(),
        Backends::new().with_transparency_leader_lease_provider(provider.clone()),
        "qualify stable leader-lease provider",
    );
    let scope = node::TransparencyLeaderLeaseScopeV1::try_new(
        [0x1A; 32],
        node::PrivacyAggregateCycleWindow {
            cycle_start_unix: 1_000,
            cycle_end_unix: 2_000,
            due_at_unix: 2_000,
        },
        [0x2A; 32],
    )
    .expect("canonical leader-lease scope");
    let acquire = node::TransparencyLeaderLeaseAcquireRequestV1::try_new(
        scope,
        2_000,
        3_000,
        0,
        configured.clone(),
    )
    .expect("canonical acquisition request");
    let acquire_wire = TransparencyLeaderLeaseAcquireRequestWireV1::from_request(&acquire);
    assert_eq!(
        acquire_wire
            .to_request()
            .expect("reconstruct canonical acquisition request"),
        acquire
    );
    let acquire_operation =
        OperationFixture::bind(&state, [0xC1; 32], ACQUIRE, LIMIT, "acquire lease");
    let (acquire_request, acquired_result) = acquire_operation.dispatch(1, &acquire_wire);
    let acquired = acquire_operation
        .decode::<TransparencyLeaderLeaseGrantWireV1>(&acquired_result)
        .to_grant()
        .expect("reconstruct acquired grant");
    assert_eq!(acquired.fencing_token(), 1);
    assert_eq!(provider.acquire_calls.load(Ordering::SeqCst), 1);

    let renew = node::TransparencyLeaderLeaseRenewRequestV1::try_new(
        acquired.clone(),
        2_500,
        4_000,
        acquired.fencing_token(),
    )
    .expect("canonical renewal request");
    let renew_wire = TransparencyLeaderLeaseRenewRequestWireV1::from_request(&renew);
    assert_eq!(
        renew_wire
            .to_request()
            .expect("reconstruct canonical renewal request"),
        renew
    );
    let renew_operation = OperationFixture::bind(&state, [0xC2; 32], RENEW, LIMIT, "renew lease");
    let (renew_request, renewed_result) = renew_operation.dispatch(2, &renew_wire);
    let renewed = renew_operation
        .decode::<TransparencyLeaderLeaseGrantWireV1>(&renewed_result)
        .to_grant()
        .expect("reconstruct renewed grant");
    assert_eq!(renewed.fencing_token(), 2);
    assert_eq!(provider.renew_calls.load(Ordering::SeqCst), 1);

    let release = node::TransparencyLeaderLeaseReleaseRequestV1::try_new(renewed.clone(), 3_000)
        .expect("canonical release request");
    let release_wire = TransparencyLeaderLeaseReleaseRequestWireV1::from_request(&release);
    assert_eq!(
        release_wire
            .to_request()
            .expect("reconstruct canonical release request"),
        release
    );
    let release_operation =
        OperationFixture::bind(&state, [0xC3; 32], RELEASE, LIMIT, "release lease");
    let (release_request, released_result) = release_operation.dispatch(3, &release_wire);
    let receipt = release_operation
        .decode::<TransparencyLeaderLeaseReleaseReceiptWireV1>(&released_result)
        .to_receipt()
        .expect("reconstruct release receipt");
    assert_eq!(receipt.lease_id(), renewed.lease_id());
    assert_eq!(receipt.fencing_token(), renewed.fencing_token());
    assert_eq!(provider.release_calls.load(Ordering::SeqCst), 1);

    let mut substituted_request = acquire_wire;
    substituted_request.provider_binding.revision += 1;
    OperationFixture::bind(
        &state,
        [0xC4; 32],
        ACQUIRE,
        LIMIT,
        "substituted acquisition",
    )
    .assert_invalid(4, &substituted_request, BrokerError::BindingMismatch);
    assert_eq!(
        provider.acquire_calls.load(Ordering::SeqCst),
        1,
        "substituted binding fails before provider evaluation"
    );

    let unit = canonical_unit(LIMIT);
    for request in [&acquire_request, &renew_request, &release_request] {
        assert!(make_operation_response(request, STATUS_CONFLICT_V1, unit.clone()).is_ok());
        assert!(make_operation_response(request, STATUS_AMBIGUOUS_V1, unit.clone()).is_ok());
    }
}

#[test]
fn fenced_privacy_nested_payload_rejects_compressed_noncanonical_and_allocation_bombs() {
    validate_fenced_privacy_publication_payload_len(PRIVACY_PAYLOAD)
        .expect("accept exact fenced privacy payload ceiling");
    rejected_case(
        validate_fenced_privacy_publication_payload_len(PRIVACY_PAYLOAD + 1).err(),
        format_args!("cap + 1 is rejected without allocating the claimed payload"),
    );

    let request = sample_fenced_privacy_request();
    let wire = FencedPrivacyPublicationRequestWireV1::from_request(&request);
    let canonical = request.canonical_payload().to_vec();
    let publication =
        norito::decode_canonical::<manifest::ModerationLedgerCyclePublicationV1>(&canonical)
            .expect("decode trusted canonical fenced-publication fixture");
    let compressed =
        norito::to_compressed_bytes(&publication, Some(norito::CompressionConfig::default()))
            .expect("encode compressed fenced-publication negative");
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let noncanonical = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::core::to_bytes(&publication)
            .expect("encode alternate-layout fenced-publication negative")
    };
    assert_ne!(noncanonical, canonical);
    let mut trailing = canonical.clone();
    trailing.push(0);

    for invalid in [
        compressed.as_slice(),
        noncanonical.as_slice(),
        trailing.as_slice(),
    ] {
        let mut invalid_wire = wire.clone();
        invalid_wire.canonical_payload = invalid.to_vec();
        let policy = operation_decode_policy(PRIVACY_APPEND);
        let admission = isolated_decode_admission(Some(PRIVACY_APPEND), policy);
        let _scope = admission.enter();
        rejected_case(
            invalid_wire.to_request().err(),
            format_args!(
                "the wire entrypoint rejects the nested representation before reconstruction"
            ),
        );
    }

    // A valid payload under a one-byte decoded-allocation ceiling
    // models an attacker-controlled sequence allocation bomb while
    // retaining the exact production schema and outer framing.
    let bomb_policy = DecodeResourcePolicyV1::new(
        (PRIVACY_PAYLOAD, PRIVACY_PAYLOAD),
        (PRIVACY_PAYLOAD, 1),
        (0, 0),
        64,
        (PRIVACY_PAYLOAD, 2 * PRIVACY_PAYLOAD),
    );
    let bomb_admission = isolated_decode_admission(Some(PRIVACY_APPEND), bomb_policy);
    let _bomb_scope = bomb_admission.enter();
    rejected_case(
        decode_fenced_privacy_publication_with_admission(&canonical, &bomb_admission).err(),
        format_args!("nested decoded allocations obey the active broker admission"),
    );
}

#[test]
fn fenced_privacy_nested_payload_charges_full_broker_admission() {
    let request = sample_fenced_privacy_request();
    let wire = FencedPrivacyPublicationRequestWireV1::from_request(&request);
    let policy = operation_decode_policy(PRIVACY_APPEND);
    let expected_decode =
        decode_resource_budget(wire.canonical_payload.len(), PRIVACY_PAYLOAD, policy)
            .expect("derive fenced-publication nested decode budget");
    let expected_charge = expected_decode
        .composed_charge_bytes
        .checked_mul(2)
        .and_then(|bytes| bytes.checked_add(wire.canonical_payload.len()))
        .expect("fenced-publication accounting charge fits usize");
    let admission = isolated_decode_admission(Some(PRIVACY_APPEND), policy);
    let scope = admission.enter();
    assert_eq!(
        wire.to_request()
            .expect("reconstruct bounded fenced publication"),
        request
    );
    drop(scope);
    assert_eq!(
        admission
            .usage
            .lock()
            .expect("fenced-publication usage lock")
            .consumed_bytes,
        expected_charge,
        "one retained clone and both decode-plus-canonical-encode phases are charged"
    );
    assert!(
        OPERATION_CUMULATIVE_PHASES_V1.retained_values
            >= FENCED_PRIVACY_SERVER_PHASES_V1.retained_values
            && OPERATION_CUMULATIVE_PHASES_V1.decoded_values
                >= FENCED_PRIVACY_SERVER_PHASES_V1.decoded_values,
        "the full server validation/dispatch/response path remains within inventory"
    );
}

#[test]
fn fenced_privacy_publisher_operation_is_canonical_bounded_and_read_back() {
    const OPERATION: u16 = PRIVACY_APPEND;
    const LIMIT: usize = MAX_FENCED_PRIVACY_PUBLICATION_FRAME_BYTES_V1;
    assert_known_operations(&[OPERATION], LIMIT);

    let binding = privacy_publisher_binding();
    let qualification =
        qualification_from_binding(&binding).expect("exact publisher qualification");
    let provider = Arc::new(PrivacyIo::exact());
    let state = single_provider_state(
        "fenced-privacy-publisher-test-chain",
        binding.clone(),
        Backends::new().with_fenced_privacy_publisher(provider.clone()),
        "qualify stable fenced privacy publisher",
    );
    let publish = sample_fenced_privacy_request();
    let wire = FencedPrivacyPublicationRequestWireV1::from_request(&publish);
    let decode_policy = operation_decode_policy(OPERATION);
    let decode_admission = isolated_decode_admission(Some(OPERATION), decode_policy);
    let _decode_scope = decode_admission.enter();
    assert_eq!(
        wire.to_request()
            .expect("reconstruct canonical fenced publication"),
        publish
    );
    let wire_debug = format!("{wire:?}");
    assert!(wire_debug.contains("canonical_payload_len"));
    assert!(!wire_debug.contains("canonical_payload:"));
    assert!(!wire_debug.contains(&format!("{:?}", wire.canonical_payload)));

    let operation =
        OperationFixture::bind(&state, [0xD1; 32], OPERATION, LIMIT, "fenced publication");
    let (request, result) = operation.dispatch(1, &wire);
    let receipt = operation
        .decode::<FencedPrivacyPublicationReceiptWireV1>(&result)
        .to_receipt(&publish, &binding.handle, qualification)
        .expect("decode verified fenced publication receipt");
    assert!(matches!(
        receipt.disposition(),
        node::FencedPrivacyPublicationDispositionV1::Appended
    ));
    assert_eq!(receipt.included_head(), receipt.readback_head());
    assert_eq!(provider.compare_and_append_calls.load(Ordering::SeqCst), 1);

    let mut tampered = wire.clone();
    tampered.payload_digest[0] ^= 1;
    OperationFixture::bind(
        &state,
        [0xD2; 32],
        OPERATION,
        LIMIT,
        "tampered fenced publication",
    )
    .assert_invalid(2, &tampered, BrokerError::Rejected);
    assert_eq!(
        provider.compare_and_append_calls.load(Ordering::SeqCst),
        1,
        "noncanonical request fails before provider evaluation"
    );

    let substituted_provider = Arc::new(PrivacyIo::substituted_receipt());
    let substituted_state = single_provider_state(
        "fenced-privacy-substituted-receipt-test-chain",
        binding,
        Backends::new().with_fenced_privacy_publisher(substituted_provider.clone()),
        "qualify publisher whose receipt is substituted",
    );
    ambiguous_err((dispatch_server_operation(&substituted_state, &request)).err());
    assert_eq!(
        substituted_provider
            .compare_and_append_calls
            .load(Ordering::SeqCst),
        1
    );

    let unit = canonical_unit(LIMIT);
    assert!(make_operation_response(&request, STATUS_CONFLICT_V1, unit.clone()).is_ok());
    assert!(make_operation_response(&request, STATUS_AMBIGUOUS_V1, unit).is_ok());
}

#[test]
fn fenced_privacy_head_reader_operation_is_canonical_bounded_and_exact() {
    const OPERATION: u16 = OPERATION_FENCED_PRIVACY_READ_HEAD_WITH_ANCESTRY_V1;
    const LIMIT: usize = MAX_FENCED_PRIVACY_HEAD_FRAME_BYTES_V1;
    assert_known_operations(&[OPERATION], LIMIT);

    let binding = privacy_reader_binding();
    let reader = Arc::new(PrivacyIo::exact());
    let state = single_provider_state(
        "fenced-privacy-head-reader-test-chain",
        binding.clone(),
        Backends::new().with_fenced_privacy_head_reader(reader.clone()),
        "qualify stable fenced privacy head reader",
    );
    let (head, publication) = sample_fenced_privacy_head_evidence();
    let required_ancestors = vec![head];
    let required_publications = vec![publication];
    let wire = FencedPrivacyHeadReadRequestWireV1::from_required_evidence(
        &required_ancestors,
        &required_publications,
    );
    assert_eq!(
        wire.to_required_evidence()
            .expect("reconstruct exact fenced head evidence"),
        (required_ancestors.clone(), required_publications.clone())
    );
    let operation =
        OperationFixture::bind(&state, [0xE1; 32], OPERATION, LIMIT, "fenced head read");
    let (request, result) = operation.dispatch(1, &wire);
    let proof = operation
        .decode::<FencedTransparencyHeadAncestryProofWireV1>(&result)
        .to_proof(&required_ancestors, &required_publications)
        .expect("decode exact authenticated ancestry proof");
    assert_eq!(proof.authoritative_head(), Some(head));
    assert_eq!(proof.verified_ancestors(), required_ancestors);
    assert_eq!(proof.verified_publications(), required_publications);
    assert_eq!(reader.read_calls.load(Ordering::SeqCst), 1);

    let genesis_wire = FencedPrivacyHeadReadRequestWireV1::from_required_evidence(&[], &[]);
    let genesis_operation = OperationFixture::bind(
        &state,
        [0xE2; 32],
        OPERATION,
        LIMIT,
        "authenticated genesis read",
    );
    let (_, genesis_result) = genesis_operation.dispatch(2, &genesis_wire);
    let genesis_proof = genesis_operation
        .decode::<FencedTransparencyHeadAncestryProofWireV1>(&genesis_result)
        .to_proof(&[], &[])
        .expect("decode authenticated genesis proof");
    assert_eq!(genesis_proof.authoritative_head(), None);
    assert_eq!(reader.read_calls.load(Ordering::SeqCst), 2);

    let mut malformed = wire.clone();
    malformed.version = node::FENCED_TRANSPARENCY_PUBLICATION_VERSION_V1.wrapping_add(1);
    OperationFixture::bind(
        &state,
        [0xE3; 32],
        OPERATION,
        LIMIT,
        "malformed fenced head read",
    )
    .assert_invalid(3, &malformed, BrokerError::Rejected);
    assert_eq!(reader.read_calls.load(Ordering::SeqCst), 2);

    let excessive = FencedPrivacyHeadReadRequestWireV1 {
        version: node::FENCED_TRANSPARENCY_PUBLICATION_VERSION_V1,
        required_ancestors: vec![
            FencedTransparencyTargetHeadWireV1::from_head(head);
            MAX_FENCED_PRIVACY_HEAD_EVIDENCE_ITEMS_V1 + 1
        ],
        required_publications: Vec::new(),
    };
    OperationFixture::bind(
        &state,
        [0xE4; 32],
        OPERATION,
        LIMIT,
        "excessive fenced head evidence",
    )
    .assert_invalid(4, &excessive, BrokerError::Rejected);
    assert_eq!(reader.read_calls.load(Ordering::SeqCst), 2);

    let substituted_reader = Arc::new(PrivacyIo::substituted_proof());
    let substituted_state = single_provider_state(
        "fenced-privacy-substituted-head-proof-test-chain",
        binding.clone(),
        Backends::new().with_fenced_privacy_head_reader(substituted_reader.clone()),
        "qualify head reader that substitutes proof evidence",
    );
    rejected((dispatch_server_operation(&substituted_state, &request)).err());
    assert_eq!(substituted_reader.read_calls.load(Ordering::SeqCst), 1);

    let drift_reader = Arc::new(PrivacyIo::drifting_after_read());
    let drift_state = single_provider_state(
        "fenced-privacy-head-read-drift-test-chain",
        binding,
        Backends::new().with_fenced_privacy_head_reader(drift_reader.clone()),
        "head reader is stable before its authenticated read",
    );
    stale_err((dispatch_server_operation(&drift_state, &request)).err());
    assert_eq!(drift_reader.read_calls.load(Ordering::SeqCst), 1);

    let unit = canonical_unit(LIMIT);
    protocol_err((make_operation_response(&request, STATUS_CONFLICT_V1, unit.clone())).err());
    protocol_err((make_operation_response(&request, STATUS_AMBIGUOUS_V1, unit.clone())).err());
    assert!(make_operation_response(&request, STATUS_UNAVAILABLE_V1, unit).is_ok());
}

#[test]
fn por_replay_archive_binding_is_exact_bounded_and_drift_checked() {
    let binding = por_archive_binding();
    let exact = por_replay_archive_exact_binding(&binding).expect("exact replay-archive binding");
    let (limits, bounds) = por_replay_archive_configured_proof_bounds(&binding)
        .expect("bounded replay-archive proof policy");
    assert_eq!(limits.max_successor_receipts, 1_024);
    assert_eq!(limits.max_successor_proof_bytes, 1_048_576);
    assert_eq!(bounds.max_successor_receipts(), 1_024);
    assert_eq!(bounds.max_successor_proof_bytes(), 1_048_576);
    accept_binding(&binding);
    accept_observation(&binding, &observation(&binding));

    let backends =
        Backends::new().with_por_finalized_replay_archive(Arc::new(PorArchive::exact(exact)));
    validate_exact_backend_set(std::slice::from_ref(&binding), &backends)
        .expect("accept exact PoR archive backend set");
    make_server_observation(&binding, &backends)
        .expect("stable exact replay archive qualifies twice");
    server_case(
        validate_exact_backend_set(&[], &backends).err(),
        ServerError::BackendSetMismatch,
    );

    let mut confused = binding.clone();
    confused.pop_credential_runtime_binding = pop_binding().pop_credential_runtime_binding;
    assert!(validate_wire_binding(&confused).is_err());

    let mut missing_limits = binding.clone();
    missing_limits.por_replay_archive_proof_limits = None;
    assert!(validate_wire_binding(&missing_limits).is_err());

    let mut zero_limits = binding.clone();
    zero_limits
        .por_replay_archive_proof_limits
        .as_mut()
        .expect("proof limits")
        .max_successor_receipts = 0;
    assert!(validate_wire_binding(&zero_limits).is_err());

    let mut excessive_limits = binding.clone();
    excessive_limits
        .por_replay_archive_proof_limits
        .as_mut()
        .expect("proof limits")
        .max_successor_proof_bytes = u64::try_from(MAX_POR_REPLAY_ARCHIVE_SUCCESSOR_PROOF_BYTES_V1)
        .expect("proof ceiling fits u64")
        + 1;
    assert!(validate_wire_binding(&excessive_limits).is_err());

    let later = node::PorFinalizedReplayArchiveBindingV1::try_new(
        exact.archive_id,
        exact.revision + 1,
        exact.policy_digest,
        exact.signing_public_key,
    )
    .expect("valid drifted replay-archive binding");
    let drifted = Backends::new()
        .with_por_finalized_replay_archive(Arc::new(PorArchive::drifting(exact, later)));
    assert_binding_mismatch(&binding, &drifted);
}

#[test]
fn por_replay_archive_lookup_results_round_trip_found_and_absent() {
    let binding = por_archive_binding();
    let exact = por_replay_archive_exact_binding(&binding).expect("exact replay-archive binding");
    let (limits, bounds) = por_replay_archive_configured_proof_bounds(&binding)
        .expect("bounded replay-archive proof policy");
    let record = por_replay_archive_record_fixture();
    let receipt_digest =
        node::PorFinalizedReplayArchiveReceiptV1::signing_digest(exact, &record, None)
            .expect("derive replay-archive receipt digest");
    let receipt = node::PorFinalizedReplayArchiveReceiptV1::try_new(
        exact,
        &record,
        None,
        test_signature(&receipt_digest),
    )
    .expect("authenticate replay-archive receipt");

    let found_request = PorReplayArchiveLookupRequestWireV1 {
        challenge_id: record.challenge_id(),
        expected_checkpoint_head: receipt,
        max_successor_receipts: limits.max_successor_receipts,
        max_successor_proof_bytes: limits.max_successor_proof_bytes,
    };
    let found = node::PorFinalizedReplayArchiveLookupV1::Found(Box::new(
        node::PorFinalizedReplayArchiveReadbackV1 {
            record: record.clone(),
            receipt,
            successor_receipts: Vec::new(),
        },
    ));
    let found_wire =
        por_replay_archive_lookup_to_wire(found.clone(), &found_request, exact, bounds)
            .expect("validate and encode found lookup");
    let found_bytes = encode_canonical(&found_wire, POR_FRAME).expect("encode found lookup wire");
    let found_decoded =
        decode_canonical::<PorReplayArchiveLookupOutcomeWireV1>(&found_bytes, POR_FRAME)
            .expect("decode found lookup wire");
    assert_eq!(found_decoded, found_wire);
    assert_eq!(
        por_replay_archive_lookup_from_wire(&found_decoded, &found_request, &binding,),
        Ok(found)
    );

    let absent_challenge_id = [0xFA; 32];
    let absence_digest = node::PorFinalizedReplayArchiveAbsenceProofV1::signing_digest(
        exact,
        absent_challenge_id,
        receipt,
    )
    .expect("derive replay-archive absence digest");
    let absence = node::PorFinalizedReplayArchiveAbsenceProofV1::try_new(
        exact,
        absent_challenge_id,
        receipt,
        test_signature(&absence_digest),
    )
    .expect("authenticate replay-archive absence proof");
    let absent_request = PorReplayArchiveLookupRequestWireV1 {
        challenge_id: absent_challenge_id,
        expected_checkpoint_head: receipt,
        max_successor_receipts: limits.max_successor_receipts,
        max_successor_proof_bytes: limits.max_successor_proof_bytes,
    };
    let absent = node::PorFinalizedReplayArchiveLookupV1::Absent(Box::new(absence));
    let absent_wire =
        por_replay_archive_lookup_to_wire(absent.clone(), &absent_request, exact, bounds)
            .expect("validate and encode absent lookup");
    let absent_bytes =
        encode_canonical(&absent_wire, POR_FRAME).expect("encode absent lookup wire");
    let absent_decoded =
        decode_canonical::<PorReplayArchiveLookupOutcomeWireV1>(&absent_bytes, POR_FRAME)
            .expect("decode absent lookup wire");
    assert_eq!(absent_decoded, absent_wire);
    assert_eq!(
        por_replay_archive_lookup_from_wire(&absent_decoded, &absent_request, &binding,),
        Ok(absent)
    );

    let mut substituted_request = absent_request;
    substituted_request.challenge_id = [0xFB; 32];
    rejected(
        (por_replay_archive_lookup_from_wire(&absent_decoded, &substituted_request, &binding))
            .err(),
    );
}

#[test]
fn por_replay_archive_operations_are_bounded_and_append_is_ambiguous() {
    const CONTROL_LIMIT: usize = MAX_POR_REPLAY_ARCHIVE_CONTROL_FRAME_BYTES_V1;
    const DATA_LIMIT: usize = POR_FRAME;
    let operations = [
        OPERATION_POR_REPLAY_ARCHIVE_READINESS_V1,
        OPERATION_POR_REPLAY_ARCHIVE_CURRENT_HEAD_V1,
        OPERATION_POR_REPLAY_ARCHIVE_APPEND_V1,
        OPERATION_POR_REPLAY_ARCHIVE_LOOKUP_V1,
    ];
    for operation in operations {
        assert!(operation_is_known(operation));
    }
    assert_known_operations(&operations[..2], CONTROL_LIMIT);
    assert_known_operations(&operations[2..], DATA_LIMIT);

    let binding = por_archive_binding();
    let exact = por_replay_archive_exact_binding(&binding).expect("exact replay-archive binding");
    let state = single_provider_state(
        "por-replay-archive-test-chain",
        binding.clone(),
        Backends::new().with_por_finalized_replay_archive(Arc::new(PorArchive::exact(exact))),
        "qualify stable replay archive",
    );
    for (request_id, operation_id) in [
        (1, OPERATION_POR_REPLAY_ARCHIVE_READINESS_V1),
        (2, OPERATION_POR_REPLAY_ARCHIVE_CURRENT_HEAD_V1),
    ] {
        let operation = OperationFixture::bind(
            &state,
            [0xA1; 32],
            operation_id,
            CONTROL_LIMIT,
            "replay-archive control",
        );
        let (_, result) = operation.dispatch(request_id, &());
        if operation_id == OPERATION_POR_REPLAY_ARCHIVE_READINESS_V1 {
            operation.decode::<()>(&result);
        } else {
            assert_eq!(
                operation.decode::<Option<node::PorFinalizedReplayArchiveReceiptV1>>(&result),
                None
            );
        }
    }

    let invalid_append = PorReplayArchiveAppendRequestWireV1 {
        canonical_record: Vec::new(),
        expected_previous_head: None,
    };
    let append_request = OperationFixture::bind(
        &state,
        [0xA2; 32],
        OPERATION_POR_REPLAY_ARCHIVE_APPEND_V1,
        DATA_LIMIT,
        "malformed replay-archive append",
    )
    .assert_invalid(3, &invalid_append, BrokerError::Rejected);
    let unit = canonical_unit(MAX_OPERATION_FRAME_BYTES_V1);
    assert!(
        make_operation_response(&append_request, STATUS_AMBIGUOUS_V1, unit.clone(),).is_ok(),
        "append is the only replay-archive operation allowed to be ambiguous"
    );

    let lookup_request = OperationFixture::for_state(&state, [0xA3; 32])
        .request(4, OPERATION_POR_REPLAY_ARCHIVE_LOOKUP_V1, unit.clone())
        .expect("construct lookup envelope");
    protocol_err((make_operation_response(&lookup_request, STATUS_AMBIGUOUS_V1, unit)).err());
}
