#[test]
fn register_manifest_with_alias_persists_binding() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let alias = default_alias_binding();
    let instruction = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: Some(alias.clone()),
        successor_of: None,
    };

    instruction
        .execute(&alice(), &mut stx)
        .expect("register manifest with alias");

    let stored = stx.default_pin_manifest().expect("manifest stored");
    let stored_alias = stored.alias.as_ref().expect("alias stored");
    assert_eq!(stored_alias.name, alias.name);
    assert_eq!(stored_alias.namespace, alias.namespace);
    let alias_record = stx
        .world
        .manifest_aliases
        .get(&ManifestAliasId::from(&alias))
        .expect("alias binding stored");
    assert!(alias_record.targets_manifest(&default_digest()));
    assert_eq!(alias_record.bound_epoch, 5);
}

#[test]
fn approve_manifest_with_alias_records_council_digest() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let alias = default_alias_binding();

    let register = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: Some(alias.clone()),
        successor_of: None,
    };
    register
        .execute(&alice(), &mut stx)
        .expect("register manifest");

    let stored_record = stx
        .default_pin_manifest()
        .cloned()
        .expect("manifest stored");
    let council_key = checked_ed25519_keypair();
    set_council_approval_policy(
        &mut stx,
        1,
        vec![council_approval_signer("council-a", &council_key, 0, None)],
    );
    let (envelope, _) = build_envelope(&stored_record, &council_key);

    ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    }
    .execute(&alice(), &mut stx)
    .expect("approve manifest");

    let alias_id = ManifestAliasId::from(&alias);
    let alias_record = stx
        .world
        .manifest_aliases
        .get(&alias_id)
        .expect("alias record stored");
    assert!(alias_record.targets_manifest(&default_digest()));
    assert_eq!(alias_record.bound_epoch, 5);
    assert_eq!(alias_record.expiry_epoch, default_policy().retention_epoch);
    let stored = stx
        .default_pin_manifest()
        .expect("manifest stored after approval");
    assert!(stored.council_envelope_digest.is_some());
}

#[test]
fn register_manifest_auto_issues_replication_order_for_matching_capacity() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, mut declaration) = capacity_record_with_owner(&alice());
    declaration.valid_from_epoch = 4;
    declaration.valid_until_epoch = 20;
    seed_provider_owners(&mut stx, &[provider], &alice());
    stx.world
        .capacity_declarations
        .insert(provider, declaration);

    let mut manifest = manifest_fixture(0xAA);
    manifest.pin_policy.min_replicas = 1;
    let manifest_digest = ManifestDigest::from_manifest(&manifest).expect("derive manifest digest");
    RegisterPinManifest {
        manifest_payload: manifest.encode().expect("encode manifest"),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), &mut stx)
    .expect("register manifest");

    let (_order_id, order) = stx
        .world
        .replication_orders
        .iter()
        .next()
        .expect("auto replication order stored");
    assert_eq!(order.manifest_digest, manifest_digest);
    assert_eq!(order.issued_epoch, 5);
    assert_eq!(order.deadline_epoch, 6);

    let decoded = norito::decode_from_bytes::<ReplicationOrderV1>(&order.canonical_order)
        .expect("decode order");
    assert_eq!(decoded.target_replicas, 1);
    assert_eq!(decoded.assignments.len(), 1);
    assert_eq!(decoded.assignments[0].provider_id, *provider.as_bytes());
    assert_eq!(decoded.assignments[0].slice_gib, 1);
}

#[test]
fn automatic_replication_skips_provider_without_completion_authority() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, mut declaration) = capacity_record_with_owner(&alice());
    declaration.valid_from_epoch = 4;
    declaration.valid_until_epoch = 20;
    stx.world.provider_owners.insert(provider, alice());
    stx.world
        .capacity_declarations
        .insert(provider, declaration);

    let mut manifest = manifest_fixture(0xAA);
    manifest.pin_policy.min_replicas = 1;
    RegisterPinManifest {
        manifest_payload: manifest.encode().expect("encode manifest"),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), &mut stx)
    .expect("manifest registration remains valid without an eligible replication provider");

    assert!(
        stx.world.replication_orders.iter().next().is_none(),
        "automatic replication must not assign a provider without a completion authority"
    );
}

#[test]
fn automatic_replication_timestamp_overflow_fails_before_fee_or_state_mutation() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, mut declaration) = capacity_record_with_owner(&alice());
    declaration.valid_from_epoch = 0;
    declaration.valid_until_epoch = u64::MAX;
    seed_provider_owners(&mut stx, &[provider], &alice());
    stx.world
        .capacity_declarations
        .insert(provider, declaration);
    let fee_before = PinFeeSnapshot::capture(&stx, alice());

    let mut manifest = manifest_fixture(0xAA);
    manifest.pin_policy.min_replicas = 1;
    manifest.pin_policy.retention_epoch = u64::MAX;
    let error = RegisterPinManifest {
        manifest_payload: manifest.encode().expect("encode manifest"),
        submitted_epoch: u64::MAX - 1,
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("automatic replication time overflow must fail closed");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("issuance time overflow")
    ));
    assert_eq!(stx.world.pin_manifests.iter().count(), 0);
    assert_eq!(stx.world.replication_orders.iter().count(), 0);
    fee_before.assert_unchanged(&stx);
}

#[test]
fn approval_replication_overflow_does_not_publish_pending_alias() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, mut declaration) = capacity_record_with_owner(&alice());
    declaration.valid_from_epoch = 0;
    declaration.valid_until_epoch = u64::MAX;
    seed_provider_owners(&mut stx, &[provider], &alice());
    stx.world
        .capacity_declarations
        .insert(provider, declaration);

    let alias = default_alias_binding();
    let mut policy = default_policy();
    policy.min_replicas = 1;
    let approval_epoch = u64::MAX / AUTO_REPLICATION_ORDER_SECS_PER_EPOCH + 1;
    policy.retention_epoch = approval_epoch + 1;
    let record = PinManifestRecord::new(
        default_digest(),
        default_root_cid(),
        default_chunker(),
        default_chunk_digest(),
        por_root_for_manifest(default_digest()),
        default_content_length(),
        policy,
        alice(),
        approval_epoch,
        Some(alias.clone()),
        None,
        Metadata::default(),
    );
    stx.world
        .pin_manifests
        .insert(default_digest(), record.clone());
    let council_key = checked_ed25519_keypair();
    set_council_approval_policy(
        &mut stx,
        1,
        vec![council_approval_signer("council-a", &council_key, 0, None)],
    );
    let (envelope, _) = build_envelope(&record, &council_key);

    let error = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: approval_epoch,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("automatic replication overflow must fail approval atomically");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("issuance time overflow")
    ));
    assert_eq!(
        stx.world
            .pin_manifests
            .get(&default_digest())
            .expect("pending manifest remains")
            .status,
        PinStatus::Pending
    );
    assert!(
        stx.world
            .manifest_aliases
            .get(&ManifestAliasId::from(&alias))
            .is_none(),
        "failed approval must not publish the pending alias"
    );
    assert_eq!(stx.world.replication_orders.iter().count(), 0);
}

#[test]
fn register_manifest_rejects_duplicate_alias_binding() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let alias = default_alias_binding();
    let duplicate_alias = alias_binding_for(
        second_digest(),
        "sora",
        "docs",
        6,
        default_policy().retention_epoch,
    );
    let first = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: Some(alias.clone()),
        successor_of: None,
    };
    first
        .execute(&alice(), &mut stx)
        .expect("first alias registration succeeds");
    let fee_after_first = PinFeeSnapshot::capture(&stx, alice());

    let second = RegisterPinManifest {
        manifest_payload: manifest_payload_for_seed(0xBB),
        submitted_epoch: 6,
        alias: Some(duplicate_alias),
        successor_of: None,
    };
    let err = second
        .execute(&alice(), &mut stx)
        .expect_err("duplicate alias must be rejected");

    match err {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => assert!(
            message.contains("alias `sora/docs` is already bound"),
            "unexpected error message: {message}"
        ),
        other => panic!("unexpected error: {other:?}"),
    }
    fee_after_first.assert_unchanged(&stx);
}

#[test]
fn register_manifest_rejects_duplicate_digest() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), &mut stx)
    .expect("first manifest registration succeeds");
    let fee_after_first = PinFeeSnapshot::capture(&stx, alice());

    let err = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 6,
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("duplicate manifest digest must be rejected");
    let message = match err {
        InstructionExecutionError::InvariantViolation(message) => message.to_string(),
        other => panic!("unexpected error: {other:?}"),
    };
    assert!(
        message.contains("already registered"),
        "unexpected error message: {message}"
    );
    fee_after_first.assert_unchanged(&stx);
}

#[test]
fn register_manifest_rejects_empty_alias_proof_without_side_effects() {
    let alias = ManifestAliasBinding {
        name: "docs".into(),
        namespace: "sora".into(),
        proof: Vec::new(),
    };
    assert_alias_registration_rejected_without_fee(alias, "alias proof must not be empty");
}

#[test]
fn register_manifest_rejects_oversized_alias_proof_without_side_effects() {
    let alias = ManifestAliasBinding {
        name: "docs".into(),
        namespace: "sora".into(),
        proof: vec![0xA5; MAX_ALIAS_PROOF_BYTES + 1],
    };
    assert_alias_registration_rejected_without_fee(alias, "maximum is");
}

#[test]
fn register_manifest_rejects_alias_proof_alias_mismatch_without_side_effects() {
    let mut alias = alias_binding_for(
        default_digest(),
        "sora",
        "other",
        5,
        default_policy().retention_epoch,
    );
    alias.name = "docs".to_owned();
    assert_alias_registration_rejected_without_fee(
        alias,
        "does not match requested alias `sora/docs`",
    );
}

#[test]
fn register_manifest_rejects_alias_proof_with_wrong_epoch_commitments() {
    assert_alias_registration_rejected_without_fee(
        alias_binding_for(
            default_digest(),
            "sora",
            "docs",
            4,
            default_policy().retention_epoch,
        ),
        "alias proof bound_at",
    );
    assert_alias_registration_rejected_without_fee(
        alias_binding_for(default_digest(), "sora", "docs", 5, 41),
        "alias proof expiry_epoch",
    );
}

#[test]
fn register_manifest_rejects_alias_whitespace_without_side_effects() {
    let alias = ManifestAliasBinding {
        name: "docs ".into(),
        namespace: "sora".into(),
        proof: Vec::new(),
    };
    assert_alias_registration_rejected_without_fee(alias, "surrounding whitespace");
}

#[test]
fn register_manifest_rejects_malformed_alias_proof_without_side_effects() {
    let alias = ManifestAliasBinding {
        name: "docs".into(),
        namespace: "sora".into(),
        proof: vec![0xFF, 0x00, 0xAA],
    };
    assert_alias_registration_rejected_without_fee(alias, "alias proof failed verification");
}

#[test]
fn register_manifest_rejects_stale_alias_record_without_side_effects() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let requested_alias = default_alias_binding();
    let stale_alias = alias_binding_for(second_digest(), "sora", "docs", 0, 0);
    let stale_record = ManifestAliasRecord::new(stale_alias.clone(), second_digest(), bob(), 1, 10);
    stx.world
        .manifest_aliases
        .insert(ManifestAliasId::from(&stale_alias), stale_record);
    let fee_before = PinFeeSnapshot::capture(&stx, alice());

    let err = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: Some(requested_alias),
        successor_of: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("stale alias record must reject registration");

    match err {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => assert!(
            message.contains("alias `sora/docs` is already associated"),
            "unexpected error message: {message}"
        ),
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(
        stx.world.pin_manifests.get(&default_digest()).is_none(),
        "rejected stale-alias registration must not store a pin manifest"
    );
    fee_before.assert_unchanged(&stx);
}

#[test]
fn register_manifest_rejects_alias_proof_manifest_mismatch() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let fee_before = PinFeeSnapshot::capture(&stx, alice());

    let mismatched_alias = alias_binding_for(
        second_digest(),
        "sora",
        "docs",
        5,
        default_policy().retention_epoch,
    );
    let instruction = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: Some(mismatched_alias),
        successor_of: None,
    };

    let err = instruction
        .execute(&alice(), &mut stx)
        .expect_err("registration must reject mismatched alias proof");

    match err {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => assert!(
            message.contains(
                "alias proof manifest CID does not match content root registered for manifest"
            ),
            "unexpected error message: {message}"
        ),
        other => panic!("unexpected error: {other:?}"),
    }
    fee_before.assert_unchanged(&stx);
}

#[test]
fn register_manifest_rejects_invalid_alias_characters() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let fee_before = PinFeeSnapshot::capture(&stx, alice());
    let alias = ManifestAliasBinding {
        name: "Docs".into(),
        namespace: "sora".into(),
        proof: Vec::new(),
    };
    let instruction = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: Some(alias),
        successor_of: None,
    };

    let err = instruction
        .execute(&alice(), &mut stx)
        .expect_err("registration must reject invalid alias");

    match err {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => assert!(
            message.contains("alias name `Docs`"),
            "unexpected error message: {message}"
        ),
        other => panic!("unexpected error: {other:?}"),
    }
    fee_before.assert_unchanged(&stx);
}

#[test]
fn register_manifest_with_approved_predecessor_persists_successor_of() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    RegisterPinManifest {
        manifest_payload: manifest_payload_for_seed(0xBB),
        submitted_epoch: 4,
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), &mut stx)
    .expect("register predecessor manifest");

    RegisterPinManifest {
        manifest_payload: manifest_payload_for_seed(0xCC),
        submitted_epoch: 6,
        alias: None,
        successor_of: Some(second_digest()),
    }
    .execute(&alice(), &mut stx)
    .expect("register successor manifest");

    let stored = stx
        .world
        .pin_manifests
        .get(&third_digest())
        .expect("successor manifest stored");
    assert_eq!(stored.successor_of, Some(second_digest()));
    assert_eq!(stored.status, PinStatus::Approved(6));
}

#[derive(Clone, Copy)]
enum PredecessorFailureCase {
    SelfReference,
    Unregistered,
    Pending,
    Retired,
    CycleClosure,
    ExistingCycle,
}

fn assert_predecessor_rejected(case: PredecessorFailureCase) {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    match case {
        PredecessorFailureCase::Pending => {
            insert_pending_manifest(&mut stx, second_digest(), [0xEE; 32]);
        }
        PredecessorFailureCase::Retired => insert_manifest_with_status(
            &mut stx,
            second_digest(),
            [0xEE; 32],
            None,
            PinStatus::Retired(7),
        ),
        PredecessorFailureCase::CycleClosure => insert_manifest_with_status(
            &mut stx,
            second_digest(),
            [0xEE; 32],
            Some(third_digest()),
            PinStatus::Approved(5),
        ),
        PredecessorFailureCase::ExistingCycle => {
            insert_manifest_with_status(
                &mut stx,
                second_digest(),
                [0xEE; 32],
                Some(third_digest()),
                PinStatus::Approved(5),
            );
            insert_manifest_with_status(
                &mut stx,
                third_digest(),
                [0xEF; 32],
                Some(second_digest()),
                PinStatus::Approved(5),
            );
        }
        PredecessorFailureCase::SelfReference | PredecessorFailureCase::Unregistered => {}
    }
    let fee_before = PinFeeSnapshot::capture(&stx, alice());
    let (manifest_payload, submitted_epoch, predecessor, expected_message) = match case {
        PredecessorFailureCase::SelfReference => (
            default_manifest_payload(),
            5,
            default_digest(),
            "cannot declare itself as successor",
        ),
        PredecessorFailureCase::Unregistered => (
            default_manifest_payload(),
            5,
            second_digest(),
            "is not registered",
        ),
        PredecessorFailureCase::Pending => (
            default_manifest_payload(),
            5,
            second_digest(),
            "must be approved before registering successor",
        ),
        PredecessorFailureCase::Retired => (
            default_manifest_payload(),
            8,
            second_digest(),
            "was retired at epoch 7",
        ),
        PredecessorFailureCase::CycleClosure => (
            manifest_payload_for_seed(0xCC),
            6,
            second_digest(),
            "would create a cycle",
        ),
        PredecessorFailureCase::ExistingCycle => (
            manifest_payload_for_seed(0xDD),
            6,
            second_digest(),
            "forms a cycle",
        ),
    };
    let err = RegisterPinManifest {
        manifest_payload,
        submitted_epoch,
        alias: None,
        successor_of: Some(predecessor),
    }
    .execute(&alice(), &mut stx)
    .expect_err("invalid predecessor chain must be rejected");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains(expected_message),
        "unexpected error message: {message}"
    );
    fee_before.assert_unchanged(&stx);
}

#[test]
fn register_manifest_rejects_self_successor_reference() {
    assert_predecessor_rejected(PredecessorFailureCase::SelfReference);
}

#[test]
fn register_manifest_rejects_unregistered_predecessor() {
    assert_predecessor_rejected(PredecessorFailureCase::Unregistered);
}

#[test]
fn register_manifest_rejects_pending_predecessor() {
    assert_predecessor_rejected(PredecessorFailureCase::Pending);
}

#[test]
fn register_manifest_rejects_retired_predecessor() {
    assert_predecessor_rejected(PredecessorFailureCase::Retired);
}

#[test]
fn register_manifest_rejects_successor_cycle_closure() {
    assert_predecessor_rejected(PredecessorFailureCase::CycleClosure);
}

#[test]
fn register_manifest_rejects_existing_cycle_in_predecessor_chain() {
    assert_predecessor_rejected(PredecessorFailureCase::ExistingCycle);
}

#[test]
fn approve_manifest_records_council_digest_for_auto_approved_manifest() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let stored_record = register_default_manifest(&mut stx, 5);
    let council_key = checked_ed25519_keypair();
    let (envelope, _) = build_trusted_envelope(&mut stx, &stored_record, &council_key);
    let expected_digest = {
        let hash = blake3_hash(&envelope);
        let mut out = [0u8; 32];
        out.copy_from_slice(hash.as_bytes());
        out
    };

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    };
    approve
        .execute(&alice(), &mut stx)
        .expect("approve manifest");

    let stored = stx.default_pin_manifest().expect("manifest stored");
    assert!(matches!(stored.status, PinStatus::Approved(5)));
    assert_eq!(stored.council_envelope_digest, Some(expected_digest));
}

#[test]
fn approve_manifest_rejects_mismatched_manifest_digest() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let stored_record = register_default_manifest(&mut stx, 5);
    let council_key = checked_ed25519_keypair();
    let (envelope, _signature_hex) = build_trusted_envelope(&mut stx, &stored_record, &council_key);

    let mut invalid_json =
        String::from_utf8(envelope.clone()).expect("envelope is valid UTF-8 JSON");
    let manifest_hex = hex::encode(default_digest().as_bytes());
    let bogus_manifest = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
    invalid_json = invalid_json.replacen(&manifest_hex, bogus_manifest, 1);
    let invalid_envelope = invalid_json.into_bytes();

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 7,
        council_envelope: Some(invalid_envelope),
        council_envelope_digest: None,
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("approval must reject mismatched manifest digest");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("manifest digest"),
        "unexpected error message: {message}"
    );
}

#[test]
fn approve_manifest_rejects_invalid_signature() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let stored_record = register_default_manifest(&mut stx, 5);
    let council_key = checked_ed25519_keypair();
    let (envelope, signature_hex) = build_trusted_envelope(&mut stx, &stored_record, &council_key);

    let mut modified_signature =
        hex::decode(&signature_hex).expect("signature hex decodes cleanly");
    modified_signature[0] ^= 0xFF;
    let bad_signature_hex = hex::encode(modified_signature);

    let mut invalid_json =
        String::from_utf8(envelope.clone()).expect("envelope is valid UTF-8 JSON");
    invalid_json = invalid_json.replacen(&signature_hex, &bad_signature_hex, 1);
    let invalid_envelope = invalid_json.into_bytes();

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 7,
        council_envelope: Some(invalid_envelope),
        council_envelope_digest: None,
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("approval must reject invalid signature");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("failed to verify council signature")
            || message.contains("invalid council signature material"),
        "unexpected error message: {message}"
    );
}

#[test]
fn approve_manifest_rejects_all_zero_signature_material() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let stored_record = register_default_manifest(&mut stx, 5);
    let council_key = checked_ed25519_keypair();
    let (envelope, signature_hex) = build_trusted_envelope(&mut stx, &stored_record, &council_key);
    let inert_signature_hex = hex::encode([0_u8; 64]);

    let mut invalid_json =
        String::from_utf8(envelope.clone()).expect("envelope is valid UTF-8 JSON");
    invalid_json = invalid_json.replacen(&signature_hex, &inert_signature_hex, 1);
    let invalid_envelope = invalid_json.into_bytes();

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 7,
        council_envelope: Some(invalid_envelope),
        council_envelope_digest: None,
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("approval must reject all-zero signature material");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("signature payload must not be all zero"),
        "unexpected error message: {message}"
    );
}

#[test]
fn approve_manifest_rejects_inert_or_malformed_ed25519_signer_key() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let stored_record = register_default_manifest(&mut stx, 5);
    let council_key = checked_ed25519_keypair();
    let (envelope, _signature_hex) = build_trusted_envelope(&mut stx, &stored_record, &council_key);
    let (_, signer_bytes) = council_key
        .public_key()
        .try_to_bytes()
        .expect("council signer key bytes");
    let signer_hex = hex::encode(signer_bytes);

    for (label, malformed_signer) in [
        ("all-zero", [0_u8; 32]),
        ("small-order", SMALL_ORDER_ED25519_R),
        ("noncanonical", NONCANONICAL_ED25519_R),
    ] {
        let malformed_signer_hex = hex::encode(malformed_signer);
        let mut invalid_json =
            String::from_utf8(envelope.clone()).expect("envelope is valid UTF-8 JSON");
        invalid_json = invalid_json.replacen(&signer_hex, &malformed_signer_hex, 1);

        let approve = ApprovePinManifest {
            digest: default_digest(),
            approved_epoch: 7,
            council_envelope: Some(invalid_json.into_bytes()),
            council_envelope_digest: None,
        };
        let err = approve
            .execute(&alice(), &mut stx)
            .expect_err("approval must reject malformed signer public key material");
        let message = match err {
            InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
                message,
            )) => message,
            other => panic!("unexpected error for {label} signer key: {other:?}"),
        };
        assert!(
            message.contains("failed to parse council signer"),
            "{label} signer key produced unexpected error message: {message}"
        );
    }
}

#[test]
fn approve_manifest_rejects_malformed_ed25519_signature_r() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let stored_record = register_default_manifest(&mut stx, 5);
    let council_key = checked_ed25519_keypair();
    let (envelope, signature_hex) = build_trusted_envelope(&mut stx, &stored_record, &council_key);

    for (label, replacement_r) in [
        ("small-order", SMALL_ORDER_ED25519_R),
        ("noncanonical", NONCANONICAL_ED25519_R),
    ] {
        let mut modified_signature =
            hex::decode(&signature_hex).expect("signature hex decodes cleanly");
        modified_signature[..replacement_r.len()].copy_from_slice(&replacement_r);
        let bad_signature_hex = hex::encode(modified_signature);

        let mut invalid_json =
            String::from_utf8(envelope.clone()).expect("envelope is valid UTF-8 JSON");
        invalid_json = invalid_json.replacen(&signature_hex, &bad_signature_hex, 1);

        let approve = ApprovePinManifest {
            digest: default_digest(),
            approved_epoch: 7,
            council_envelope: Some(invalid_json.into_bytes()),
            council_envelope_digest: None,
        };
        let err = approve
            .execute(&alice(), &mut stx)
            .expect_err("approval must reject malformed signature R");
        let message = smart_contract_error_message(&err);
        assert!(
            message.contains("invalid council signature material"),
            "{label} signature R produced unexpected error message: {message}"
        );
        assert!(
            !message.contains("failed to verify council signature"),
            "{label} signature R reached backend verification: {message}"
        );
    }
}

#[test]
fn approve_manifest_rejects_self_selected_signer_and_below_quorum() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    insert_pending_manifest(&mut stx, default_digest(), default_chunk_digest());
    let record = stx
        .default_pin_manifest()
        .expect("pending manifest")
        .clone();

    let trusted_key = checked_ed25519_keypair();
    let second_trusted_key = checked_ed25519_keypair();
    let attacker_key = checked_ed25519_keypair();
    set_council_approval_policy(
        &mut stx,
        1,
        vec![council_approval_signer("council-a", &trusted_key, 0, None)],
    );
    let (attacker_envelope, _) = build_envelope(&record, &attacker_key);
    let untrusted_error = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: Some(attacker_envelope),
        council_envelope_digest: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("an envelope must not self-select its approval key");
    assert!(matches!(
        untrusted_error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("not present in the governed approval roster")
    ));

    set_council_approval_policy(
        &mut stx,
        2,
        vec![
            council_approval_signer("council-a", &trusted_key, 0, None),
            council_approval_signer("council-b", &second_trusted_key, 0, None),
        ],
    );
    let (single_signature_envelope, _) = build_envelope(&record, &trusted_key);
    let quorum_error = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: Some(single_signature_envelope),
        council_envelope_digest: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("one trusted signature must not satisfy a two-signer quorum");
    assert!(matches!(
        quorum_error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("has 1 active trusted signatures")
            && message.contains("approval quorum is 2")
    ));
    let stored = stx.default_pin_manifest().expect("manifest remains stored");
    assert_eq!(stored.status, PinStatus::Pending);
    assert!(stored.council_envelope_digest.is_none());
}

#[test]
fn approve_manifest_rejects_not_yet_active_governed_signer() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    insert_pending_manifest(&mut stx, default_digest(), default_chunk_digest());
    let record = stx
        .default_pin_manifest()
        .expect("pending manifest")
        .clone();
    let active_key = checked_ed25519_keypair();
    let future_key = checked_ed25519_keypair();
    set_council_approval_policy(
        &mut stx,
        1,
        vec![
            council_approval_signer("council-active", &active_key, 0, None),
            council_approval_signer("council-future", &future_key, 2, None),
        ],
    );
    let (envelope, _) = build_envelope(&record, &future_key);

    let error = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("a scheduled future key must not approve early");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("is not active until block 2")
            && message.contains("executing block is 1")
    ));
    assert_eq!(
        stx.world
            .pin_manifests
            .get(&default_digest())
            .expect("manifest remains stored")
            .status,
        PinStatus::Pending
    );
}

#[test]
fn approve_manifest_rejects_revoked_signer_despite_backdated_approval_epoch() {
    let state = make_state();
    let mut block = state.block(repair_block_header(10, 0));
    let mut stx = block.sorafs_test_transaction();
    let record = PinManifestRecord::new(
        default_digest(),
        default_root_cid(),
        default_chunker(),
        default_chunk_digest(),
        por_root_for_manifest(default_digest()),
        default_content_length(),
        default_policy(),
        alice(),
        0,
        None,
        None,
        Metadata::default(),
    );
    stx.world
        .pin_manifests
        .insert(default_digest(), record.clone());
    let current_key = checked_ed25519_keypair();
    let revoked_key = checked_ed25519_keypair();
    set_council_approval_policy(
        &mut stx,
        1,
        vec![
            council_approval_signer("council-current", &current_key, 0, None),
            council_approval_signer("council-revoked", &revoked_key, 0, Some(10)),
        ],
    );
    let (envelope, _) = build_envelope(&record, &revoked_key);

    let error = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 0,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("caller-selected approval epoch must not backdate signer authority");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("was revoked at block 10")
            && message.contains("executing block is 10")
    ));
    let stored = stx.default_pin_manifest().expect("manifest remains stored");
    assert_eq!(stored.status, PinStatus::Pending);
    assert!(stored.council_envelope_digest.is_none());
}

#[test]
fn council_envelope_rejects_resource_and_canonicalization_attacks() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    insert_pending_manifest(&mut stx, default_digest(), default_chunk_digest());
    let record = stx
        .default_pin_manifest()
        .expect("pending manifest")
        .clone();
    let council_key = checked_ed25519_keypair();
    let policy = council_approval_policy(
        1,
        vec![council_approval_signer("council-a", &council_key, 0, None)],
    );
    let (envelope, _) = build_envelope(&record, &council_key);
    verify_council_envelope(&record, &envelope, &policy, 1).expect("baseline envelope verifies");

    let oversized = vec![b' '; MAX_COUNCIL_ENVELOPE_BYTES + 1];
    assert!(council_envelope_error(&record, &oversized, &policy, 1).contains("expected 1..="));

    let baseline: Value = json::from_slice(&envelope).expect("parse baseline envelope");

    let mut unknown_top = baseline.clone();
    unknown_top
        .as_object_mut()
        .expect("envelope object")
        .insert("unexpected".into(), Value::from(true));
    assert!(
        council_envelope_error(
            &record,
            &json::to_vec(&unknown_top).expect("encode unknown-field envelope"),
            &policy,
            1,
        )
        .contains("unknown field")
    );

    let mut unknown_signature_field = baseline.clone();
    unknown_signature_field
        .get_mut("signatures")
        .and_then(Value::as_array_mut)
        .and_then(|signatures| signatures.first_mut())
        .and_then(Value::as_object_mut)
        .expect("signature object")
        .insert("weight".into(), Value::from(1_u64));
    assert!(
        council_envelope_error(
            &record,
            &json::to_vec(&unknown_signature_field)
                .expect("encode signature unknown-field envelope"),
            &policy,
            1,
        )
        .contains("unknown field")
    );

    let mut invalid_multihash_type = baseline.clone();
    invalid_multihash_type
        .get_mut("signatures")
        .and_then(Value::as_array_mut)
        .and_then(|signatures| signatures.first_mut())
        .and_then(Value::as_object_mut)
        .expect("signature object")
        .insert("signer_multihash".into(), Value::from(7_u64));
    assert!(
        council_envelope_error(
            &record,
            &json::to_vec(&invalid_multihash_type).expect("encode invalid multihash type envelope"),
            &policy,
            1,
        )
        .contains("must be a string")
    );

    let mut uppercase_signer = baseline.clone();
    let signer = uppercase_signer
        .get_mut("signatures")
        .and_then(Value::as_array_mut)
        .and_then(|signatures| signatures.first_mut())
        .and_then(Value::as_object_mut)
        .expect("signature object")
        .get("signer")
        .and_then(Value::as_str)
        .expect("signer hex")
        .to_ascii_uppercase();
    uppercase_signer
        .get_mut("signatures")
        .and_then(Value::as_array_mut)
        .and_then(|signatures| signatures.first_mut())
        .and_then(Value::as_object_mut)
        .expect("signature object")
        .insert("signer".into(), Value::from(signer));
    assert!(
        council_envelope_error(
            &record,
            &json::to_vec(&uppercase_signer).expect("encode uppercase envelope"),
            &policy,
            1,
        )
        .contains("lowercase hex")
    );

    let mut duplicate_signer = baseline.clone();
    let signatures = duplicate_signer
        .get_mut("signatures")
        .and_then(Value::as_array_mut)
        .expect("signature array");
    let first_signature = signatures[0].clone();
    signatures.push(first_signature);
    assert!(
        council_envelope_error(
            &record,
            &json::to_vec(&duplicate_signer).expect("encode duplicate signer envelope"),
            &policy,
            1,
        )
        .contains("distinct signer keys")
    );

    let mut signature_flood = baseline.clone();
    let signatures = signature_flood
        .get_mut("signatures")
        .and_then(Value::as_array_mut)
        .expect("signature array");
    let first_signature = signatures[0].clone();
    signatures.resize(MAX_COUNCIL_ENVELOPE_SIGNATURES + 1, first_signature);
    assert!(
        council_envelope_error(
            &record,
            &json::to_vec(&signature_flood).expect("encode signature flood"),
            &policy,
            1,
        )
        .contains("maximum")
    );

    for aliases in [
        vec![Value::from("sorafs.sf1@1.0.0"), Value::from("unknown")],
        vec![
            Value::from("sorafs.sf1@1.0.0"),
            Value::from("sorafs.sf1@1.0.0"),
        ],
    ] {
        let mut invalid_aliases = baseline.clone();
        invalid_aliases
            .as_object_mut()
            .expect("envelope object")
            .insert("profile_aliases".into(), Value::Array(aliases));
        let message = council_envelope_error(
            &record,
            &json::to_vec(&invalid_aliases).expect("encode invalid aliases"),
            &policy,
            1,
        );
        assert!(
            message.contains("unknown profile alias") || message.contains("repeats profile alias"),
            "unexpected aliases error: {message}"
        );
    }
}

#[test]
fn approve_manifest_rejects_digest_mismatch() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let stored_record = register_default_manifest(&mut stx, 5);
    let council_key = checked_ed25519_keypair();
    let (envelope, _signature_hex) = build_trusted_envelope(&mut stx, &stored_record, &council_key);

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 7,
        council_envelope: Some(envelope),
        council_envelope_digest: Some([0x42; 32]),
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("approval must reject digest mismatch");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("approval digest mismatch"),
        "unexpected error message: {message}"
    );
}

#[test]
fn approve_manifest_rejects_provided_digest_mismatch_with_envelope() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let stored_record = register_default_manifest(&mut stx, 5);
    let council_key = checked_ed25519_keypair();
    let (envelope, _) = build_trusted_envelope(&mut stx, &stored_record, &council_key);

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: Some(envelope),
        council_envelope_digest: Some([0x24; 32]),
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("approval must reject provided digest mismatch with envelope");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("approval digest mismatch with provided envelope"),
        "unexpected error message: {message}"
    );
}

#[test]
fn approve_manifest_rejects_unknown_manifest() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: None,
        council_envelope_digest: None,
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("approval must reject unknown manifest");
    let message = match err {
        InstructionExecutionError::InvariantViolation(message) => message.to_string(),
        other => panic!("unexpected error: {other:?}"),
    };
    assert!(
        message.contains("not registered"),
        "unexpected error message: {message}"
    );
}

#[test]
fn approve_manifest_rejects_different_epoch_for_auto_approved_manifest() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_default_manifest(&mut stx, 5);

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 7,
        council_envelope: None,
        council_envelope_digest: None,
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("approval must reject different epoch");
    let message = match err {
        InstructionExecutionError::InvariantViolation(message) => message.to_string(),
        other => panic!("unexpected error: {other:?}"),
    };
    assert!(
        message.contains("already approved with different epoch"),
        "unexpected error message: {message}"
    );
}

#[derive(Clone, Copy)]
enum ReapprovalDigestCase {
    Implicit,
    Explicit,
}

fn assert_reapproval_accepts_stored_digest(case: ReapprovalDigestCase) {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let expected_digest = stx
        .default_pin_manifest()
        .expect("manifest stored")
        .council_envelope_digest
        .expect("digest recorded");

    ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: None,
        council_envelope_digest: match case {
            ReapprovalDigestCase::Implicit => None,
            ReapprovalDigestCase::Explicit => Some(expected_digest),
        },
    }
    .execute(&alice(), &mut stx)
    .expect("re-approval should reuse the stored digest");

    let stored = stx.default_pin_manifest().expect("manifest stored");
    assert_eq!(stored.council_envelope_digest, Some(expected_digest));
    assert!(matches!(stored.status, PinStatus::Approved(5)));
}

#[test]
fn approve_manifest_reapproval_accepts_stored_digest_without_payload() {
    assert_reapproval_accepts_stored_digest(ReapprovalDigestCase::Implicit);
}

#[test]
fn approve_manifest_reapproval_accepts_matching_stored_digest() {
    assert_reapproval_accepts_stored_digest(ReapprovalDigestCase::Explicit);
}

#[test]
fn approve_manifest_reapproval_rejects_valid_replacement_envelope() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let record = stx.default_pin_manifest().expect("manifest stored").clone();
    let expected_digest = record
        .council_envelope_digest
        .expect("initial approval digest recorded");
    let replacement_key = checked_ed25519_keypair();
    stx.gov
        .sorafs_pin_policy
        .approval_signers
        .push(council_approval_signer(
            "council-b",
            &replacement_key,
            0,
            None,
        ));
    let (replacement, _) = build_envelope(&record, &replacement_key);

    let error = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: Some(replacement),
        council_envelope_digest: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("a valid alternate envelope must not rewrite approval history");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("cannot replace its stored council envelope digest")
    ));

    let stored = stx.default_pin_manifest().expect("manifest remains stored");
    assert_eq!(stored.council_envelope_digest, Some(expected_digest));
    assert_eq!(stored.status, PinStatus::Approved(5));
}

#[test]
fn approve_manifest_reapproval_rejects_mismatched_stored_digest() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: None,
        council_envelope_digest: Some([0x77; 32]),
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("re-approval must reject mismatched stored digest");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("stored council envelope digest"),
        "unexpected error message: {message}"
    );
}

#[test]
fn approve_manifest_reapproval_requires_payload_without_stored_digest() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_default_manifest(&mut stx, 5);

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: None,
        council_envelope_digest: None,
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("re-approval must require payload when no digest is stored");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("re-approval requires council envelope payload"),
        "unexpected error message: {message}"
    );
}

#[test]
fn approve_pending_manifest_rejects_provided_digest_without_envelope() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    insert_pending_manifest(&mut stx, default_digest(), default_chunk_digest());

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 9,
        council_envelope: None,
        council_envelope_digest: Some([0x66; 32]),
    };
    let error = approve
        .execute(&alice(), &mut stx)
        .expect_err("pending approval must require the actual envelope");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("requires council envelope payload")
    ));

    let stored = stx.default_pin_manifest().expect("manifest stored");
    assert!(matches!(stored.status, PinStatus::Pending));
    assert_eq!(stored.council_envelope_digest, None);
}

#[test]
fn approve_pending_manifest_requires_envelope_or_digest() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    insert_pending_manifest(&mut stx, default_digest(), default_chunk_digest());

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 9,
        council_envelope: None,
        council_envelope_digest: None,
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("pending approval should require envelope or digest");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("approval requires council envelope payload"),
        "unexpected error message: {message}"
    );
}

#[test]
fn approve_pending_manifest_rejects_invalid_signature_without_side_effects() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let alias = default_alias_binding();
    let record = insert_pending_manifest_with_alias(
        &mut stx,
        default_digest(),
        default_chunk_digest(),
        alias.clone(),
    );
    let council_key = checked_ed25519_keypair();
    let (envelope, signature_hex) = build_trusted_envelope(&mut stx, &record, &council_key);

    let mut modified_signature =
        hex::decode(&signature_hex).expect("signature hex decodes cleanly");
    modified_signature[0] ^= 0xAA;
    let bad_signature_hex = hex::encode(modified_signature);
    let mut invalid_json =
        String::from_utf8(envelope.clone()).expect("envelope is valid UTF-8 JSON");
    invalid_json = invalid_json.replacen(&signature_hex, &bad_signature_hex, 1);

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 9,
        council_envelope: Some(invalid_json.into_bytes()),
        council_envelope_digest: None,
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("pending approval must reject invalid signature");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("failed to verify council signature")
            || message.contains("invalid council signature material"),
        "unexpected error message: {message}"
    );

    let stored = stx
        .default_pin_manifest()
        .expect("pending manifest remains stored");
    assert!(matches!(stored.status, PinStatus::Pending));
    assert!(stored.council_envelope_digest.is_none());
    assert!(
        stx.world
            .manifest_aliases
            .get(&ManifestAliasId::from(&alias))
            .is_none(),
        "failed approval must not bind the pending alias"
    );
}

#[test]
fn approve_pending_manifest_rejects_alias_collision_without_side_effects() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let alias = default_alias_binding();
    let record = insert_pending_manifest_with_alias(
        &mut stx,
        default_digest(),
        default_chunk_digest(),
        alias.clone(),
    );
    let stale_alias = alias_binding_for(second_digest(), "sora", "docs", 0, 0);
    let stale_record = ManifestAliasRecord::new(stale_alias.clone(), second_digest(), bob(), 1, 10);
    let alias_id = ManifestAliasId::from(&stale_alias);
    stx.world
        .manifest_aliases
        .insert(alias_id.clone(), stale_record);

    let council_key = checked_ed25519_keypair();
    let (envelope, _) = build_trusted_envelope(&mut stx, &record, &council_key);
    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 9,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("pending approval must reject alias collision");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("alias `sora/docs` is already associated"),
        "unexpected error message: {message}"
    );

    let stored = stx
        .default_pin_manifest()
        .expect("pending manifest remains stored");
    assert!(matches!(stored.status, PinStatus::Pending));
    assert!(stored.council_envelope_digest.is_none());
    let stale = stx
        .world
        .manifest_aliases
        .get(&alias_id)
        .expect("stale alias record remains");
    assert!(stale.targets_manifest(&second_digest()));
}

#[test]
fn approve_pending_manifest_rejects_digest_mismatch_with_envelope_without_side_effects() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let alias = default_alias_binding();
    let record = insert_pending_manifest_with_alias(
        &mut stx,
        default_digest(),
        default_chunk_digest(),
        alias.clone(),
    );
    let council_key = checked_ed25519_keypair();
    let (envelope, _) = build_trusted_envelope(&mut stx, &record, &council_key);

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 9,
        council_envelope: Some(envelope),
        council_envelope_digest: Some([0x99; 32]),
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("pending approval must reject mismatched supplied digest");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("approval digest mismatch with provided envelope"),
        "unexpected error message: {message}"
    );

    let stored = stx
        .default_pin_manifest()
        .expect("pending manifest remains stored");
    assert!(matches!(stored.status, PinStatus::Pending));
    assert!(stored.council_envelope_digest.is_none());
    assert!(
        stx.world
            .manifest_aliases
            .get(&ManifestAliasId::from(&alias))
            .is_none(),
        "failed digest-mismatch approval must not bind the pending alias"
    );
}

#[test]
fn approve_manifest_reapproval_rejects_digest_without_stored_digest() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_default_manifest(&mut stx, 5);

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: None,
        council_envelope_digest: Some([0x12; 32]),
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("re-approval should reject digest-only input without stored digest");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("because no digest is stored"),
        "unexpected error message: {message}"
    );
}

#[test]
fn approve_manifest_rejects_retired_manifest() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_default_manifest(&mut stx, 5);

    let retire = RetirePinManifest {
        digest: default_digest(),
        retired_epoch: 8,
        reason: Some("superseded".into()),
    };
    retire.execute(&alice(), &mut stx).expect("retire manifest");

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 8,
        council_envelope: None,
        council_envelope_digest: None,
    };
    let err = approve
        .execute(&alice(), &mut stx)
        .expect_err("approval must reject retired manifest");
    let message = match err {
        InstructionExecutionError::InvariantViolation(message) => message.to_string(),
        other => panic!("unexpected error: {other:?}"),
    };
    assert!(
        message.contains("is retired and cannot be approved"),
        "unexpected error message: {message}"
    );
}

#[test]
fn retire_manifest_marks_record() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_default_manifest(&mut stx, 5);

    let retire = RetirePinManifest {
        digest: default_digest(),
        retired_epoch: 10,
        reason: Some("superseded".into()),
    };
    retire.execute(&alice(), &mut stx).expect("retire manifest");

    let stored = stx.default_pin_manifest().expect("manifest stored");
    assert!(matches!(stored.status, PinStatus::Retired(10)));
    assert_eq!(stored.retirement_reason.as_deref(), Some("superseded"));
}

#[test]
fn retire_manifest_rejects_nonmonotonic_epochs_and_adversarial_reasons() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    insert_manifest_with_status(
        &mut stx,
        default_digest(),
        default_chunk_digest(),
        None,
        PinStatus::Approved(9),
    );

    for (retired_epoch, reason, expected) in [
        (4, None, "predates submission epoch"),
        (8, None, "predates approval epoch"),
    ] {
        let error = RetirePinManifest {
            digest: default_digest(),
            retired_epoch,
            reason,
        }
        .execute(&alice(), &mut stx)
        .expect_err("nonmonotonic retirement epoch must fail");
        assert!(matches!(
            error,
            InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(message)
            ) if message.contains(expected)
        ));
    }

    for reason in [
        String::new(),
        " padded".to_owned(),
        "line\nbreak".to_owned(),
        "x".repeat(MAX_RETIREMENT_REASON_BYTES + 1),
    ] {
        let error = RetirePinManifest {
            digest: default_digest(),
            retired_epoch: 9,
            reason: Some(reason),
        }
        .execute(&alice(), &mut stx)
        .expect_err("noncanonical retirement reason must fail");
        assert!(matches!(
            error,
            InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(message)
            ) if message.contains("retirement reason must be canonical")
        ));
    }

    let stored = stx.default_pin_manifest().expect("manifest remains stored");
    assert_eq!(stored.status, PinStatus::Approved(9));
    assert!(stored.retirement_reason.is_none());
}

#[test]
fn retire_manifest_rejects_conflicting_repeat_without_side_effects() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let binding = sample_alias_binding();
    BindManifestAlias {
        digest: default_digest(),
        binding: binding.clone(),
        bound_epoch: 8,
        expiry_epoch: 16,
    }
    .execute(&alice(), &mut stx)
    .expect("bind alias before retirement");

    RetirePinManifest {
        digest: default_digest(),
        retired_epoch: 10,
        reason: Some("superseded".into()),
    }
    .execute(&alice(), &mut stx)
    .expect("first retire succeeds");

    let err = RetirePinManifest {
        digest: default_digest(),
        retired_epoch: 11,
        reason: Some("different".into()),
    }
    .execute(&alice(), &mut stx)
    .expect_err("conflicting second retirement must fail");
    let message = match err {
        InstructionExecutionError::InvariantViolation(message) => message.to_string(),
        other => panic!("unexpected error: {other:?}"),
    };
    assert!(
        message.contains("already retired at epoch 10"),
        "unexpected error message: {message}"
    );

    let stored = stx.default_pin_manifest().expect("manifest remains stored");
    assert!(matches!(stored.status, PinStatus::Retired(10)));
    assert_eq!(stored.retirement_reason.as_deref(), Some("superseded"));
    assert!(
        stx.world
            .manifest_aliases
            .get(&ManifestAliasId::from(&binding))
            .is_none(),
        "retirement must keep the old alias record removed"
    );
}

#[test]
fn bind_manifest_alias_registers_record() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let binding = sample_alias_binding();
    let bind = BindManifestAlias {
        digest: default_digest(),
        binding: binding.clone(),
        bound_epoch: 8,
        expiry_epoch: 16,
    };
    bind.execute(&alice(), &mut stx).expect("bind alias");

    let stored = stx.default_pin_manifest().expect("manifest stored");
    assert_eq!(stored.alias.as_ref(), Some(&binding));

    let alias_id = ManifestAliasId::from(&binding);
    let alias_record = stx
        .world
        .manifest_aliases
        .get(&alias_id)
        .expect("alias record stored");
    assert!(alias_record.targets_manifest(&default_digest()));
    assert_eq!(alias_record.bound_epoch, 8);
    assert_eq!(alias_record.expiry_epoch, 16);
}

#[test]
fn bind_manifest_alias_rejects_duplicates() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());
    register_and_approve_manifest(&mut stx, second_digest(), chunk_digest_for_seed(0xBB));

    let binding = sample_alias_binding();
    let first = BindManifestAlias {
        digest: default_digest(),
        binding: binding.clone(),
        bound_epoch: 8,
        expiry_epoch: 16,
    };
    first.execute(&alice(), &mut stx).expect("bind alias");

    let duplicate = BindManifestAlias {
        digest: second_digest(),
        binding: alias_binding_for(second_digest(), "sora", "docs", 9, 18),
        bound_epoch: 9,
        expiry_epoch: 18,
    };
    let err = duplicate
        .execute(&alice(), &mut stx)
        .expect_err("duplicate alias must fail");
    let message = smart_contract_error_message(&err);
    assert!(message.contains("alias"), "unexpected message: {message}");

    let first_record = stx
        .default_pin_manifest()
        .expect("first manifest remains stored");
    assert_eq!(first_record.alias.as_ref(), Some(&binding));
    let second_record = stx
        .world
        .pin_manifests
        .get(&second_digest())
        .expect("second manifest remains stored");
    assert!(
        second_record.alias.is_none(),
        "failed duplicate bind must not attach the contested alias to the second manifest"
    );
    let alias_record = stx
        .world
        .manifest_aliases
        .get(&ManifestAliasId::from(&binding))
        .expect("first alias record remains");
    assert!(alias_record.targets_manifest(&default_digest()));
}

#[derive(Clone, Copy)]
enum AliasBindFailureCase {
    ExpiryBeforeBound,
    PendingManifest,
    ExpiryPastRetention,
    BoundBeforeApproval,
    UnknownManifest,
    ProofEpochMismatch,
}

fn assert_alias_bind_rejected(case: AliasBindFailureCase) {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    match case {
        AliasBindFailureCase::PendingManifest => {
            insert_pending_manifest(&mut stx, default_digest(), default_chunk_digest());
        }
        AliasBindFailureCase::UnknownManifest => {}
        _ => register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest()),
    }
    let (binding, bound_epoch, expiry_epoch, expected_message) = match case {
        AliasBindFailureCase::ExpiryBeforeBound => (
            alias_binding_for(default_digest(), "sora", "docs", 8, 7),
            8,
            7,
            "expiry epoch",
        ),
        AliasBindFailureCase::PendingManifest => (
            sample_alias_binding(),
            8,
            16,
            "must be approved before binding an alias",
        ),
        AliasBindFailureCase::ExpiryPastRetention => (
            alias_binding_for(default_digest(), "sora", "docs", 8, 43),
            8,
            43,
            "exceeds manifest retention epoch",
        ),
        AliasBindFailureCase::BoundBeforeApproval => (
            alias_binding_for(default_digest(), "sora", "docs", 4, 16),
            4,
            16,
            "precedes manifest approval epoch",
        ),
        AliasBindFailureCase::UnknownManifest => (sample_alias_binding(), 8, 16, "not registered"),
        AliasBindFailureCase::ProofEpochMismatch => (
            alias_binding_for(default_digest(), "sora", "docs", 4, 12),
            8,
            16,
            "alias proof bound_at",
        ),
    };
    let err = BindManifestAlias {
        digest: default_digest(),
        binding: binding.clone(),
        bound_epoch,
        expiry_epoch,
    }
    .execute(&alice(), &mut stx)
    .expect_err("invalid alias binding must fail");
    let message = match case {
        AliasBindFailureCase::PendingManifest | AliasBindFailureCase::UnknownManifest => {
            match err {
                InstructionExecutionError::InvariantViolation(message) => message.to_string(),
                other => panic!("unexpected error: {other:?}"),
            }
        }
        _ => smart_contract_error_message(&err).to_owned(),
    };
    assert!(
        message.contains(expected_message),
        "unexpected error message: {message}"
    );
    if matches!(case, AliasBindFailureCase::UnknownManifest) {
        assert!(
            stx.world.pin_manifests.get(&default_digest()).is_none(),
            "failed unknown-manifest bind must not create a manifest"
        );
    } else if !matches!(case, AliasBindFailureCase::ProofEpochMismatch) {
        let stored = stx.default_pin_manifest().expect("manifest remains stored");
        match case {
            AliasBindFailureCase::PendingManifest => {
                assert_eq!(stored.status, PinStatus::Pending);
            }
            AliasBindFailureCase::BoundBeforeApproval => {
                assert_eq!(stored.status, PinStatus::Approved(5));
            }
            _ => {}
        }
        assert!(stored.alias.is_none());
    }
    if !matches!(case, AliasBindFailureCase::ProofEpochMismatch) {
        assert!(
            stx.world
                .manifest_aliases
                .get(&ManifestAliasId::from(&binding))
                .is_none(),
            "failed bind must not create an alias record"
        );
    }
}

#[test]
fn bind_manifest_alias_rejects_expiry_before_bound_without_side_effects() {
    assert_alias_bind_rejected(AliasBindFailureCase::ExpiryBeforeBound);
}

#[test]
fn bind_manifest_alias_rejects_pending_manifest_without_side_effects() {
    assert_alias_bind_rejected(AliasBindFailureCase::PendingManifest);
}

#[test]
fn bind_manifest_alias_rejects_expiry_past_retention_without_side_effects() {
    assert_alias_bind_rejected(AliasBindFailureCase::ExpiryPastRetention);
}

#[test]
fn bind_manifest_alias_rejects_bound_before_approval_without_side_effects() {
    assert_alias_bind_rejected(AliasBindFailureCase::BoundBeforeApproval);
}

#[test]
fn bind_manifest_alias_rejects_unknown_manifest_without_side_effects() {
    assert_alias_bind_rejected(AliasBindFailureCase::UnknownManifest);
}

#[test]
fn bind_manifest_alias_rejects_proof_epoch_mismatch() {
    assert_alias_bind_rejected(AliasBindFailureCase::ProofEpochMismatch);
}
