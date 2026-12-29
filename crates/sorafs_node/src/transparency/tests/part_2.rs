#[test]
fn finalized_reserve_event_adapter_binds_exact_committed_cursor_and_payload() {
    let event = reserve_finalized_event_fixture(SorafsReserveLedgerEventKind::MovementApproved);
    let entry =
        reserve_finalized_event_source_entry(&event).expect("finalized reserve source entry");
    let expected_block_hash = hex::encode(event.block_hash);
    let expected_provider_id = hex::encode(
        event
            .event
            .provider_id()
            .as_ref()
            .expect("provider transition")
            .as_bytes(),
    );

    assert_eq!(
        entry.event_id,
        format!(
            "reserve-ledger:{}:{}:{}:{}",
            event.sequence, event.block_height, expected_block_hash, event.event_index
        )
    );
    assert_eq!(entry.occurred_at_unix, 1_800_000_123);
    assert_eq!(
        entry.kind,
        ModerationLedgerEntryKindV1::Custom("sorafs_reserve_movement_approved".to_string())
    );
    assert_eq!(entry.policy_digest, Some(*event.event.policy_digest()));
    assert_eq!(
        entry.subject,
        format!("reserve-provider:{expected_provider_id}")
    );
    assert!(
        entry
            .metadata
            .iter()
            .any(|item| item.key == "block_hash_hex" && item.value == expected_block_hash)
    );
    assert!(
        entry
            .metadata
            .iter()
            .any(|item| item.key == "event_kind" && item.value == "movement_approved")
    );
    assert!(
        entry
            .metadata
            .iter()
            .any(|item| item.key == "operation_id_hex" && item.value == hex::encode([0xC3; 32]))
    );
    assert!(
        entry
            .metadata
            .iter()
            .any(|item| item.key == "authority_account_digest_hex")
    );
    assert!(
        entry
            .metadata
            .iter()
            .all(|item| item.value != event.event.authority().to_string()),
        "raw authority account must not enter public transparency metadata"
    );
    let canonical = event.encode();
    assert_eq!(
        entry.payload_digest,
        reserve_source_payload_digest(
            "reserve_finalized_event",
            &[("canonical_event", canonical.as_slice())],
        )
    );
    entry.validate().expect("derived entry validates");

    let replica =
        reserve_finalized_event_source_entry(&event).expect("second replica source entry");
    assert_eq!(replica, entry);
    assert_eq!(
        replica.encode(),
        entry.encode(),
        "replicas must emit byte-identical source entries"
    );

    let mut competing_fork = event.clone();
    competing_fork.block_hash[0] ^= 0xFF;
    let competing_entry = reserve_finalized_event_source_entry(&competing_fork)
        .expect("well-formed competing cursor");
    assert_ne!(competing_entry.event_id, entry.event_id);
    assert_ne!(competing_entry.payload_digest, entry.payload_digest);
}

#[test]
fn finalized_reserve_event_adapter_maps_policy_and_appeal_kinds() {
    let policy = reserve_finalized_event_fixture(SorafsReserveLedgerEventKind::PolicyActivated);
    let policy_entry =
        reserve_finalized_event_source_entry(&policy).expect("policy activation source");
    assert_eq!(
        policy_entry.kind,
        ModerationLedgerEntryKindV1::Custom("sorafs_reserve_policy_activated".to_string())
    );
    assert_eq!(
        policy_entry.subject,
        format!(
            "reserve-policy:{}",
            hex::encode(policy.event.policy_digest())
        )
    );

    for kind in [
        SorafsReserveLedgerEventKind::AppealAccepted,
        SorafsReserveLedgerEventKind::AppealRejected,
    ] {
        let appeal = reserve_finalized_event_fixture(kind);
        let appeal_entry =
            reserve_finalized_event_source_entry(&appeal).expect("appeal outcome source");
        assert_eq!(
            appeal_entry.kind,
            ModerationLedgerEntryKindV1::AppealOutcome
        );
    }
}

#[test]
fn finalized_reserve_event_adapter_rejects_malformed_native_invariants() {
    let base = reserve_finalized_event_fixture(SorafsReserveLedgerEventKind::MovementApproved);
    let mut malformed = Vec::new();

    let mut zero_sequence = base.clone();
    zero_sequence.sequence = 0;
    malformed.push(zero_sequence);
    let mut zero_height = base.clone();
    zero_height.block_height = 0;
    malformed.push(zero_height);
    let mut zero_hash = base.clone();
    zero_hash.block_hash = [0; 32];
    malformed.push(zero_hash);

    let mut zero_policy =
        reserve_ledger_event_wire_fixture(SorafsReserveLedgerEventKind::MovementApproved);
    zero_policy.policy_digest = [0; 32];
    malformed.push(reserve_finalized_event_from_wire_fixture(&zero_policy));

    let mut sub_second_timestamp =
        reserve_ledger_event_wire_fixture(SorafsReserveLedgerEventKind::MovementApproved);
    sub_second_timestamp.occurred_at_unix_ms = 999;
    malformed.push(reserve_finalized_event_from_wire_fixture(
        &sub_second_timestamp,
    ));

    let mut missing_provider =
        reserve_ledger_event_wire_fixture(SorafsReserveLedgerEventKind::MovementApproved);
    missing_provider.provider_id = None;
    malformed.push(reserve_finalized_event_from_wire_fixture(&missing_provider));

    let mut zero_provider =
        reserve_ledger_event_wire_fixture(SorafsReserveLedgerEventKind::MovementApproved);
    zero_provider.provider_id = Some(iroha_data_model::sorafs::capacity::ProviderId::new([0; 32]));
    malformed.push(reserve_finalized_event_from_wire_fixture(&zero_provider));

    let mut zero_revision =
        reserve_ledger_event_wire_fixture(SorafsReserveLedgerEventKind::MovementApproved);
    zero_revision.provider_revision = 0;
    malformed.push(reserve_finalized_event_from_wire_fixture(&zero_revision));

    let mut missing_stage =
        reserve_ledger_event_wire_fixture(SorafsReserveLedgerEventKind::MovementApproved);
    missing_stage.resulting_lifecycle_stage = None;
    malformed.push(reserve_finalized_event_from_wire_fixture(&missing_stage));

    let mut missing_operation =
        reserve_ledger_event_wire_fixture(SorafsReserveLedgerEventKind::MovementApproved);
    missing_operation.operation_id = None;
    malformed.push(reserve_finalized_event_from_wire_fixture(
        &missing_operation,
    ));

    let mut zero_operation =
        reserve_ledger_event_wire_fixture(SorafsReserveLedgerEventKind::MovementApproved);
    zero_operation.operation_id = Some([0; 32]);
    malformed.push(reserve_finalized_event_from_wire_fixture(&zero_operation));

    let mut unexpected_operation =
        reserve_ledger_event_wire_fixture(SorafsReserveLedgerEventKind::RentCharged);
    unexpected_operation.operation_id = Some([0xE5; 32]);
    malformed.push(reserve_finalized_event_from_wire_fixture(
        &unexpected_operation,
    ));

    let mut malformed_policy =
        reserve_ledger_event_wire_fixture(SorafsReserveLedgerEventKind::PolicyActivated);
    malformed_policy.provider_id = Some(iroha_data_model::sorafs::capacity::ProviderId::new(
        [0xF6; 32],
    ));
    malformed.push(reserve_finalized_event_from_wire_fixture(&malformed_policy));

    for event in malformed {
        assert!(
            matches!(
                reserve_finalized_event_source_entry(&event),
                Err(TransparencySourceEntryAdapterError::InvalidReserveFinalizedEvent { .. })
            ),
            "malformed event unexpectedly accepted: {event:?}"
        );
    }
}

#[test]
fn concrete_source_entry_adapters_reject_invalid_sources() {
    let mut receipt = gar_receipt_fixture(GarEnforcementActionV1::GeoFence);
    receipt.receipt_id = [0; 16];
    let err =
        gar_enforcement_receipt_source_entry(&receipt).expect_err("zero GAR receipt id rejected");
    assert!(matches!(
        err,
        TransparencySourceEntryAdapterError::InvalidGarReceipt { .. }
    ));

    let mut event = moderation_governance_event_fixture();
    event.tally = None;
    let err = moderation_ballot_governance_event_source_entry(&event)
        .expect_err("invalid moderation event rejected");
    assert!(matches!(
        err,
        TransparencySourceEntryAdapterError::InvalidModerationEvent { .. }
    ));

    let mut report = appeal_finance_report_fixture();
    report.report_id = [0; 16];
    let err =
        appeal_finance_report_source_entry(&report).expect_err("invalid appeal report rejected");
    assert!(matches!(
        err,
        TransparencySourceEntryAdapterError::InvalidAppealFinanceReport { .. }
    ));

    let mut zero_height = appeal_finance_settlement_receipt_fixture();
    zero_height.finalized_block_height = 0;
    let mut zero_hash = appeal_finance_settlement_receipt_fixture();
    zero_hash.finalized_block_hash = [0; 32];
    for receipt in [zero_height, zero_hash] {
        let err = appeal_finance_settlement_receipt_source_entry(&receipt)
            .expect_err("invalid finalized cursor rejected");
        assert!(matches!(
            err,
            TransparencySourceEntryAdapterError::InvalidAppealFinanceSettlementReceipt { .. }
        ));
    }
}

#[test]
fn transparency_ledger_source_entries_build_sorted_ledger_entries() {
    let cycle_id = *b"cycle-src-test01";
    let entries = build_transparency_ledger_entries_from_source_events(
        cycle_id,
        100,
        200,
        201,
        &[
            transparency_source_entry(
                "redaction-1",
                130,
                ModerationLedgerEntryKindV1::Redaction,
                "redaction-case-1",
                0x70,
            ),
            transparency_source_entry(
                "gar-1",
                120,
                ModerationLedgerEntryKindV1::GarEnforcementReceipt,
                "gar-receipt-1",
                0x50,
            ),
            transparency_source_entry(
                "hold-1",
                130,
                ModerationLedgerEntryKindV1::LegalHold,
                "hold-case-1",
                0x60,
            ),
            transparency_source_entry(
                "appeal-1",
                110,
                ModerationLedgerEntryKindV1::AppealOutcome,
                "appeal-case-1",
                0x40,
            ),
        ],
    )
    .expect("build source ledger entries");

    assert_eq!(entries.len(), 4);
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.subject.as_str())
            .collect::<Vec<_>>(),
        vec![
            "appeal-case-1",
            "gar-receipt-1",
            "hold-case-1",
            "redaction-case-1"
        ]
    );
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.sequence)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert!(
        entries
            .iter()
            .all(|entry| entry.version == MODERATION_LEDGER_ENTRY_VERSION_V1)
    );
    assert!(entries.iter().all(|entry| entry.cycle_id == cycle_id));
    assert!(entries.iter().all(|entry| entry.validate().is_ok()));
    let ids = entries
        .iter()
        .map(|entry| entry.entry_id)
        .collect::<BTreeSet<_>>();
    assert_eq!(ids.len(), entries.len());
    assert!(!ids.contains(&[0; 16]));
}

#[test]
fn transparency_ledger_source_entries_reject_duplicate_and_out_of_window() {
    let cycle_id = *b"cycle-src-test01";
    let duplicate = transparency_source_entry(
        "gar-1",
        120,
        ModerationLedgerEntryKindV1::GarEnforcementReceipt,
        "gar-receipt-1",
        0x50,
    );

    let err = build_transparency_ledger_entries_from_source_events(
        cycle_id,
        100,
        200,
        201,
        &[duplicate.clone(), duplicate],
    )
    .expect_err("duplicate event rejected");
    assert!(matches!(
        err,
        TransparencyLedgerIngestError::DuplicateSourceEntry { .. }
    ));

    let err = build_transparency_ledger_entries_from_source_events(
        cycle_id,
        100,
        200,
        201,
        &[transparency_source_entry(
            "future-1",
            200,
            ModerationLedgerEntryKindV1::EvidenceAccess,
            "evidence-view-1",
            0x80,
        )],
    )
    .expect_err("out-of-window event rejected");
    assert!(matches!(
        err,
        TransparencyLedgerIngestError::EntryOutsideCycle { .. }
    ));
}

#[test]
fn proof_token_issuance_from_base64_verifies_and_derives_public_record() {
    let issuance = proof_token_issuance_from_base64(
        VALID_PROOF_TOKEN_B64,
        valid_signer_key(),
        Some([0x65; 32]),
        Some([0x66; 32]),
        vec![ModerationLedgerMetadataV1 {
            key: "issuer".to_string(),
            value: "gateway-a".to_string(),
        }],
    )
    .expect("valid proof-token issuance");

    assert_eq!(issuance.version, PROOF_TOKEN_ISSUANCE_VERSION_V1);
    assert_eq!(issuance.token_id, [0x61; 16]);
    assert_eq!(issuance.issued_at_unix, 1_800_000_030);
    assert_eq!(issuance.expires_at_unix, Some(1_800_086_430));
    assert_eq!(issuance.moderation_action_code, 2);
    assert_eq!(issuance.signer_key, valid_signer_key());
    assert_ne!(issuance.token_blake3, [0; 32]);
    assert_eq!(issuance.blinded_digest, [0x64; 32]);
    assert_eq!(
        issuance.entry_ids,
        vec!["denylist/global".to_string(), "gar/policy/42".to_string()]
    );
    assert_eq!(issuance.evidence_digest, Some([0x65; 32]));
    assert_eq!(issuance.policy_digest, Some([0x66; 32]));
    assert_eq!(issuance.metadata[0].key, "issuer");
}

#[test]
fn proof_token_issuance_from_base64_rejects_bad_signature_key() {
    let mut signer_key = valid_signer_key();
    signer_key[0] ^= 0x01;

    let err = proof_token_issuance_from_base64(
        VALID_PROOF_TOKEN_B64,
        signer_key,
        Some([0x65; 32]),
        None,
        Vec::new(),
    )
    .expect_err("wrong signer key must fail");

    assert!(matches!(
        err,
        ProofTokenIssuanceIngestError::InvalidSignature { .. }
    ));
}
