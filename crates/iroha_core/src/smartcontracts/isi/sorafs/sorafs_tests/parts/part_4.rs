#[test]
#[allow(clippy::too_many_lines)]
fn capacity_fee_ledger_30_day_soak_deterministic() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    stx.gov.sorafs_penalty.penalty_bond_bps = 0;
    stx.gov.sorafs_penalty.strike_threshold = u32::MAX;

    let mut schedule = PricingScheduleRecord::launch_default();
    schedule.credit = CreditPolicy {
        settlement_window_secs: SECONDS_PER_BILLING_MONTH,
        settlement_grace_secs: 0,
        low_balance_alert_bps: 1_000,
    };
    schedule.collateral = CollateralPolicy {
        multiplier_bps: 30_000,
        onboarding_discount_bps: 5_000,
        onboarding_period_secs: SECONDS_PER_BILLING_MONTH,
    };
    SetPricingSchedule {
        schedule: schedule.clone(),
    }
    .execute(&alice(), &mut stx)
    .expect("set pricing schedule");

    let mut expected_ledgers: std::collections::BTreeMap<ProviderId, CapacityFeeLedgerEntry> =
        std::collections::BTreeMap::new();
    let mut providers = Vec::new();
    for index in 0_u8..5 {
        let provider = ProviderId::new([index.wrapping_add(1); 32]);
        let committed = 256 + u64::from(index) * 32;
        let declaration = CapacityDeclarationV1 {
            version: CAPACITY_DECLARATION_VERSION_V1,
            provider_id: provider.as_bytes().to_owned(),
            stake: StakePointer {
                pool_id: [index.wrapping_add(40); 32],
                stake_amount: "1".parse().expect("canonical XOR stake"),
            },
            committed_capacity_gib: committed,
            chunker_commitments: vec![ChunkerCommitmentV1 {
                profile_id: "sorafs.sf1@1.0.0".to_string(),
                profile_aliases: None,
                committed_gib: committed,
                capability_refs: vec![CapabilityType::ToriiGateway],
            }],
            lane_commitments: Vec::new(),
            pricing: None,
            valid_from: 1_700_000_000,
            valid_until: 1_700_000_000 + (SECONDS_PER_BILLING_MONTH * 64),
            metadata: vec![CapacityMetadataEntry {
                key: PROVIDER_OWNER_METADATA_KEY.to_owned(),
                value: account_literal(&alice()),
            }],
        };
        let canonical_bytes =
            norito::to_bytes(&declaration).expect("serialize capacity declaration");
        let record = CapacityDeclarationRecord::new(
            provider,
            canonical_bytes,
            committed,
            0,
            0,
            1_800_000_000,
            Metadata::default(),
        );
        RegisterCapacityDeclaration {
            record: record.clone(),
        }
        .execute(&alice(), &mut stx)
        .expect("register capacity declaration");

        let credit = provider_credit_nanos(provider, 1_000_000_000_000_000, 12_000_000_000);
        install_provider_credit(&mut stx, credit);

        expected_ledgers.insert(
            provider,
            CapacityFeeLedgerEntry {
                provider_id: provider,
                total_declared_gib: u128::from(committed),
                last_updated_epoch: record.registered_epoch,
                ..Default::default()
            },
        );
        providers.push(provider);
    }

    let window = SECONDS_PER_BILLING_MONTH;

    for day in 0_u64..30 {
        let start = day * window;
        let end = (day + 1) * window;

        for (index, provider) in providers.iter().enumerate() {
            let index_u64 = index as u64;
            let declared = 192 + index_u64 * 16;
            let utilised = 120 + ((day + index_u64) % 48);
            let egress_bytes = (index_u64 + 1)
                .checked_mul((day + 5) * 2_048)
                .expect("soak egress bytes");
            record_capacity_window(
                &mut stx,
                *provider,
                start,
                end,
                declared,
                declared,
                utilised,
                10_000,
                9_900,
                egress_bytes,
            );

            let storage_fee = schedule
                .storage_charge(StorageClass::Hot, utilised, window)
                .expect("soak storage fee");
            let uptime_bps = u128::from(10_000_u32);
            let por_bps = u128::from(9_900_u32);
            let health_multiplier = uptime_bps
                .checked_mul(por_bps)
                .expect("soak health multiplier");
            let storage_fee = round_xor_quantity_ratio(
                &storage_fee,
                health_multiplier,
                10_000_u128 * 10_000_u128,
            )
            .expect("soak health-adjusted storage fee");
            let egress_fee = schedule
                .egress_charge_bytes(StorageClass::Hot, egress_bytes)
                .expect("soak egress fee");
            let expected_settlement = schedule
                .expected_settlement_storage_charge(StorageClass::Hot, utilised)
                .expect("soak expected settlement storage fee")
                .checked_add(&egress_fee)
                .expect("soak expected settlement sum");

            let entry =
                expected_ledgers
                    .entry(*provider)
                    .or_insert_with(|| CapacityFeeLedgerEntry {
                        provider_id: *provider,
                        ..Default::default()
                    });
            entry
                .accrue(&CapacityAccrual {
                    declared_delta_gib: u128::from(declared),
                    utilised_delta_gib: u128::from(utilised),
                    storage_fee_delta: storage_fee,
                    egress_fee_delta: egress_fee,
                    expected_settlement,
                    window_start_epoch: start,
                    window_end_epoch: end,
                    nonce: end,
                })
                .expect("soak capacity ledger accrual");
        }
    }

    let actual_ledgers: std::collections::BTreeMap<ProviderId, CapacityFeeLedgerEntry> = stx
        .world
        .capacity_fee_ledger
        .iter()
        .map(|(provider, entry)| (*provider, entry.clone()))
        .collect();

    assert_eq!(actual_ledgers.len(), providers.len());
    for provider in providers {
        let expected = expected_ledgers.get(&provider).expect("expected ledger");
        let actual = actual_ledgers.get(&provider).expect("actual ledger");
        assert_eq!(actual.total_declared_gib, expected.total_declared_gib);
        assert_eq!(actual.total_utilised_gib, expected.total_utilised_gib);
        assert_eq!(actual.storage_fee, expected.storage_fee);
        assert_eq!(actual.egress_fee, expected.egress_fee);
        assert_eq!(actual.accrued_fee, expected.accrued_fee);
        assert_eq!(actual.expected_settlement, expected.expected_settlement);
        assert_eq!(actual.penalty_slashed, Quantity::zero());
        assert_eq!(actual.penalty_events, 0);
    }

    let mut hasher = blake3::Hasher::new();
    for (provider, entry) in &actual_ledgers {
        hasher.update(provider.as_bytes());
        hasher.update(&entry.total_declared_gib.to_le_bytes());
        hasher.update(&entry.total_utilised_gib.to_le_bytes());
        hasher.update(&exact_xor_nanos(&entry.storage_fee).to_le_bytes());
        hasher.update(&exact_xor_nanos(&entry.egress_fee).to_le_bytes());
        hasher.update(&exact_xor_nanos(&entry.accrued_fee).to_le_bytes());
        hasher.update(&exact_xor_nanos(&entry.expected_settlement).to_le_bytes());
    }
    let digest = hasher.finalize().to_hex().to_string();
    // Update `expected_digest` when SoraFS capacity accrual semantics or the
    // launch pricing schedule change. Run this test with `-- --nocapture`
    // to print the current digest before refreshing the value below.
    let expected_digest = "71db9e1a17f66920cd4fe6d2bb6a1b008f9cfe1acbb3149d727fa9c80eee80d1";
    println!("capacity_soak_digest={digest}");
    assert_eq!(
        digest, expected_digest,
        "refresh the soak digest if the accrual math or launch pricing schedule changes"
    );
}

#[test]
#[allow(clippy::cast_possible_truncation)]
fn record_capacity_telemetry_charges_egress() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = register_sample_capacity(&mut stx);

    let mut schedule = PricingScheduleRecord::launch_default();
    replace_test_tier(
        &mut schedule,
        TierRate::new(
            StorageClass::Hot,
            xor_quantity_nanos(1),
            xor_quantity_nanos(2_000_000),
        ),
    );
    install_pricing_schedule(&mut stx, schedule);

    let credit = provider_credit_nanos(provider, 5_000_000_000, 0);
    install_provider_credit(&mut stx, credit);

    let telemetry = CapacityTelemetryRecord::new(
        provider,
        0,
        10,
        100,
        100,
        1,
        0,
        0,
        10_000,
        10_000,
        BYTES_PER_GIB as u64,
        0,
        0,
        0,
        0,
    )
    .with_nonce(10);
    RecordCapacityTelemetry { record: telemetry }
        .execute(&alice(), &mut stx)
        .expect("record capacity telemetry with egress");

    let ledger = capacity_fee_entry(&stx, &provider);
    let pricing = stx.world.sorafs_pricing.get();
    let expected_storage_fee = pricing
        .storage_charge(StorageClass::Hot, 1, telemetry.window_end_epoch)
        .expect("expected storage fee");
    let expected_egress_fee = pricing
        .egress_charge_bytes(StorageClass::Hot, BYTES_PER_GIB as u64)
        .expect("expected egress fee");
    let expected_settlement = pricing
        .expected_settlement_storage_charge(StorageClass::Hot, 1)
        .expect("expected settlement storage fee")
        .checked_add(&expected_egress_fee)
        .expect("expected settlement sum");
    assert_eq!(ledger.storage_fee, expected_storage_fee);
    assert_eq!(ledger.egress_fee, expected_egress_fee);
    assert_eq!(
        ledger.accrued_fee,
        expected_storage_fee
            .checked_add(&expected_egress_fee)
            .expect("bounded expected accrued fee")
    );
    assert_eq!(ledger.expected_settlement, expected_settlement);

    let credit_after = provider_credit_entry(&stx, &provider);
    let debit = expected_storage_fee
        .checked_add(&expected_egress_fee)
        .expect("expected debit sum");
    assert_eq!(
        credit_after.available_credit,
        xor_quantity_nanos(5_000_000_000)
            .checked_sub(&debit)
            .expect("fixture credit covers debit")
    );
    assert_eq!(credit_after.expected_settlement, expected_settlement);
}

#[test]
fn record_capacity_telemetry_uses_declaration_storage_class() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let mut declaration = sample_capacity_declaration();
    declaration.metadata.push(CapacityMetadataEntry {
        key: STORAGE_CLASS_METADATA_KEY.to_string(),
        value: "cold".to_string(),
    });
    let (provider, record) = capacity_record_from_declaration(declaration);

    RegisterCapacityDeclaration { record }
        .execute(&alice(), &mut stx)
        .expect("register capacity declaration");

    let key: Name = STORAGE_CLASS_METADATA_KEY
        .parse()
        .expect("metadata key parses");
    let stored = stx
        .world
        .capacity_declarations
        .get(&provider)
        .expect("declaration stored");
    let stored_value = stored
        .metadata
        .get(&key)
        .expect("metadata copied from declaration");
    let stored_str: String = stored_value
        .try_into_any()
        .expect("metadata decodes as string");
    assert_eq!(stored_str, "cold");

    let mut schedule = PricingScheduleRecord::launch_default();
    schedule.default_storage_class = StorageClass::Hot;
    replace_test_tier(
        &mut schedule,
        TierRate::new(
            StorageClass::Hot,
            xor_quantity_nanos(5_000_000),
            xor_quantity_nanos(5_000),
        ),
    );
    replace_test_tier(
        &mut schedule,
        TierRate::new(
            StorageClass::Cold,
            xor_quantity_nanos(1_000_000),
            xor_quantity_nanos(1_000),
        ),
    );
    install_pricing_schedule(&mut stx, schedule);

    let credit = provider_credit_nanos(provider, 1_000_000_000, 0);
    install_provider_credit(&mut stx, credit);

    let telemetry = CapacityTelemetryRecord::new(
        provider,
        0,
        SECONDS_PER_BILLING_MONTH,
        100,
        100,
        100,
        0,
        0,
        10_000,
        10_000,
        0,
        0,
        0,
        0,
        0,
    )
    .with_nonce(SECONDS_PER_BILLING_MONTH);
    RecordCapacityTelemetry { record: telemetry }
        .execute(&alice(), &mut stx)
        .expect("record capacity telemetry");

    let ledger = capacity_fee_entry(&stx, &provider);
    assert_eq!(ledger.storage_fee, xor_quantity_nanos(100_000_000));
}

#[test]
fn register_capacity_declaration_rejects_metadata_conflict() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let mut declaration = sample_capacity_declaration();
    declaration.metadata.push(CapacityMetadataEntry {
        key: STORAGE_CLASS_METADATA_KEY.to_string(),
        value: "cold".to_string(),
    });
    let canonical_bytes = norito::to_bytes(&declaration).expect("serialize declaration");
    let provider = ProviderId::new(declaration.provider_id);
    let mut metadata = Metadata::default();
    let key: Name = STORAGE_CLASS_METADATA_KEY
        .parse()
        .expect("metadata key parses");
    metadata.insert(key, Json::new("hot"));

    let record = CapacityDeclarationRecord::new(
        provider,
        canonical_bytes,
        declaration.committed_capacity_gib,
        9,
        10,
        20,
        metadata,
    );

    let err = RegisterCapacityDeclaration { record }
        .execute(&alice(), &mut stx)
        .expect_err("conflicting metadata must be rejected");
    let message = match err {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => message,
        other => panic!("unexpected error variant: {other:?}"),
    };
    assert!(
        message.contains("metadata conflict"),
        "unexpected error message: {message}"
    );
}

include!("../../storage_class_default_test.rs");

#[test]
fn storage_class_metadata_overrides_case_insensitively() {
    let provider = ProviderId::new([0x22; 32]);
    let mut metadata = Metadata::default();
    let key = STORAGE_CLASS_METADATA_KEY
        .parse()
        .expect("metadata key must parse");
    let _ = metadata.insert(key, Json::new("CoLd"));

    let class =
        super::storage_class_from_declaration_metadata(provider, &metadata, StorageClass::Hot)
            .expect("metadata override must succeed");
    assert_eq!(class, StorageClass::Cold);
}

#[test]
fn storage_class_metadata_rejects_invalid_value() {
    let provider = ProviderId::new([0x33; 32]);
    let mut metadata = Metadata::default();
    let key = STORAGE_CLASS_METADATA_KEY
        .parse()
        .expect("metadata key must parse");
    let _ = metadata.insert(key, Json::new("glacier"));

    let err =
        super::storage_class_from_declaration_metadata(provider, &metadata, StorageClass::Hot)
            .expect_err("invalid value must error");
    match err {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => {
            assert!(
                message.contains("must be one of hot, warm, or cold"),
                "unexpected error: {message}"
            );
        }
        other => panic!("unexpected error variant: {other:?}"),
    }
}

#[test]
fn storage_class_from_declaration_record_reads_payload_metadata() {
    let mut declaration = sample_capacity_declaration();
    declaration.metadata.push(CapacityMetadataEntry {
        key: STORAGE_CLASS_METADATA_KEY.to_string(),
        value: "cold".to_string(),
    });
    let (_provider, record) = capacity_record_from_declaration(declaration);

    let class = super::storage_class_from_declaration_record(&record, StorageClass::Hot)
        .expect("payload metadata lookup must succeed");
    assert_eq!(class, StorageClass::Cold);
}

#[test]
fn upsert_provider_credit_requires_registered_provider() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let record = provider_credit_nanos(ProviderId::new([0x55; 32]), 1_000, 0);
    let err = UpsertProviderCredit { record }
        .execute(&alice(), &mut stx)
        .expect_err("provider must exist before credit entry");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("has no registered owner"),
        "unexpected error message: {message}"
    );
}

#[test]
fn register_capacity_declaration_rejects_provider_mismatch() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (_provider, mut record) = sample_capacity_record();
    record.provider_id = ProviderId::new([0x33; 32]);
    let instruction = RegisterCapacityDeclaration { record };

    let err = instruction
        .execute(&alice(), &mut stx)
        .expect_err("payload/provider mismatch must be rejected");

    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("provider mismatch"),
        "unexpected error message: {message}"
    );
}

#[test]
fn register_capacity_declaration_rejects_committed_capacity_mismatch() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (_provider, mut record) = sample_capacity_record();
    record.committed_capacity_gib += 1;
    let instruction = RegisterCapacityDeclaration { record };

    let err = instruction
        .execute(&alice(), &mut stx)
        .expect_err("committed capacity mismatch must be rejected");

    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("committed capacity mismatch"),
        "unexpected error message: {message}"
    );
}

#[test]
fn register_capacity_declaration_rejects_noncanonical_and_resource_bomb_payloads() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, base_record) = sample_capacity_record();
    let alternate = {
        let _guard = norito::core::DecodeFlagsGuard::enter(0);
        norito::to_bytes(&sample_capacity_declaration())
            .expect("encode alternate-layout capacity declaration")
    };
    assert_ne!(alternate, base_record.declaration);
    let mut allocation_bomb = sample_capacity_declaration();
    allocation_bomb.metadata.push(CapacityMetadataEntry {
        key: "bomb".to_owned(),
        value: "x".repeat(sorafs_manifest::capacity::MAX_CAPACITY_METADATA_VALUE_BYTES + 1),
    });
    let allocation_bomb =
        norito::to_bytes(&allocation_bomb).expect("encode capacity declaration allocation bomb");
    assert!(allocation_bomb.len() <= MAX_CAPACITY_DECLARATION_PAYLOAD_BYTES);

    for (payload, expected) in [
        (Vec::new(), "invalid capacity declaration payload"),
        (vec![0xFF], "invalid capacity declaration payload"),
        (
            vec![0xA5; MAX_CAPACITY_DECLARATION_PAYLOAD_BYTES + 1],
            "invalid capacity declaration payload",
        ),
        (alternate, "invalid capacity declaration payload"),
        (allocation_bomb, "capacity declaration validation failed"),
    ] {
        let mut record = base_record.clone();
        record.declaration = payload;
        let err = RegisterCapacityDeclaration { record }
            .execute(&alice(), &mut stx)
            .expect_err("invalid capacity declaration payload must be rejected");

        let message = smart_contract_error_message(&err);
        assert!(
            message.contains(expected),
            "unexpected error message: {message}"
        );
        assert!(stx.world.capacity_declarations.get(&provider).is_none());
        assert!(stx.world.provider_owners.get(&provider).is_none());
    }
}

#[test]
fn register_provider_owner_sets_binding() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let provider = ProviderId::new([0xA1; 32]);
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    ensure_registered_account(&mut stx, &bob(), &domain_id);

    RegisterProviderOwner {
        provider_id: provider,
        owner: bob(),
    }
    .execute(&alice(), &mut stx)
    .expect("register provider owner");

    assert_eq!(
        stx.world.provider_owners.get(&provider),
        Some(&bob()),
        "binding should be inserted"
    );
    let permission = AccountPermission::from(CanOperateSorafsRepair {
        provider_id: provider,
    });
    let perms = stx
        .world
        .account_permissions
        .get(&bob())
        .expect("permissions should be seeded");
    assert!(
        perms.contains(&permission),
        "repair worker permission should be granted"
    );
}

#[test]
fn register_provider_owner_rejects_missing_owner_account() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let provider = ProviderId::new([0xA5; 32]);
    let missing_owner = checked_account_id();

    let err = RegisterProviderOwner {
        provider_id: provider,
        owner: missing_owner.clone(),
    }
    .execute(&alice(), &mut stx)
    .expect_err("owner account must exist");

    assert!(
        matches!(err, InstructionExecutionError::Find(FindError::Account(ref id)) if *id == missing_owner),
        "unexpected error: {err:?}"
    );
}

#[test]
fn register_provider_owner_rejects_rebind() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let provider = ProviderId::new([0xA2; 32]);
    stx.world.provider_owners.insert(provider, alice());

    let err = RegisterProviderOwner {
        provider_id: provider,
        owner: bob(),
    }
    .execute(&alice(), &mut stx)
    .expect_err("rebinding must fail");

    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("already owned"),
        "unexpected error message: {message}"
    );
}

#[test]
fn provider_ingest_completion_authority_requires_exact_predecessor_chain() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let provider = ProviderId::new([0xA6; 32]);
    stx.world.provider_owners.insert(provider, alice());

    let revision_one = completion_authority(&alice(), 1);
    let error = SetProviderIngestCompletionAuthority::new(
        provider,
        None,
        completion_authority(&alice(), 2),
    )
    .execute(&alice(), &mut stx)
    .expect_err("initial policy must begin at revision one");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("must begin at revision 1")
    ));
    SetProviderIngestCompletionAuthority::new(provider, None, revision_one.clone())
        .execute(&alice(), &mut stx)
        .expect("install initial completion authority");
    SetProviderIngestCompletionAuthority::new(provider, None, revision_one.clone())
        .execute(&alice(), &mut stx)
        .expect("exact initial authority replay is idempotent");
    SetProviderIngestCompletionAuthority::new(
        provider,
        Some(revision_one.clone()),
        revision_one.clone(),
    )
    .execute(&alice(), &mut stx)
    .expect("exact policy replay is idempotent");

    let mut wrong_predecessor = completion_authority(&alice(), 2);
    wrong_predecessor.signer_policy.predecessor_digest = Some([0xEE; 32]);
    let error = SetProviderIngestCompletionAuthority::new(
        provider,
        Some(revision_one.clone()),
        wrong_predecessor,
    )
    .execute(&alice(), &mut stx)
    .expect_err("substituted predecessor digest must fail");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("predecessor-bound")
    ));
    assert_eq!(
        stx.world
            .provider_ingest_completion_authorities
            .get(&provider),
        Some(&revision_one)
    );

    let revision_two = completion_authority(&alice(), 2);
    SetProviderIngestCompletionAuthority::new(provider, Some(revision_one), revision_two.clone())
        .execute(&alice(), &mut stx)
        .expect("install exact predecessor-bound successor");
    assert_eq!(
        stx.world
            .provider_ingest_completion_authorities
            .get(&provider),
        Some(&revision_two)
    );

    let mut malformed_replacement = completion_authority(&alice(), 2);
    malformed_replacement.signer_policy.policy_id = [0xB1; 32];
    let error = SetProviderIngestCompletionAuthority::new(
        provider,
        Some(revision_two.clone()),
        malformed_replacement,
    )
    .execute(&alice(), &mut stx)
    .expect_err("replacement policy identity must restart at revision one");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("replacement") && message.contains("revision 1")
    ));

    let replacement = ProviderIngestCompletionAuthorityV1::new(
        alice(),
        ProviderIngestCompletionSignerPolicyV1 {
            policy_id: [0xB1; 32],
            revision: 1,
            predecessor_digest: None,
            policy_digest: [0xB2; 32],
        },
    );
    SetProviderIngestCompletionAuthority::new(provider, Some(revision_two), replacement.clone())
        .execute(&alice(), &mut stx)
        .expect("canonical replacement policy identity starts at revision one");
    assert_eq!(
        stx.world
            .provider_ingest_completion_authorities
            .get(&provider),
        Some(&replacement)
    );
}

#[test]
fn unregister_provider_owner_removes_binding() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let provider = ProviderId::new([0xA3; 32]);
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    ensure_registered_account(&mut stx, &alice(), &domain_id);
    RegisterProviderOwner {
        provider_id: provider,
        owner: alice(),
    }
    .execute(&alice(), &mut stx)
    .expect("register provider owner");

    UnregisterProviderOwner {
        provider_id: provider,
    }
    .execute(&alice(), &mut stx)
    .expect("unregister provider owner");

    assert!(
        stx.world.provider_owners.get(&provider).is_none(),
        "binding should be removed"
    );
    let permission = AccountPermission::from(CanOperateSorafsRepair {
        provider_id: provider,
    });
    if let Some(perms) = stx.world.account_permissions.get(&alice()) {
        assert!(
            !perms.contains(&permission),
            "repair worker permission should be revoked"
        );
    }
}

#[test]
fn sorafs_provider_owner_query_resolves_binding() {
    use crate::smartcontracts::ValidSingularQuery;
    let mut state = make_state();
    let provider = ProviderId::new([0xA4; 32]);
    state.world.provider_owners.insert(provider, alice());

    let query = iroha_data_model::query::sorafs::prelude::FindSorafsProviderOwner {
        provider_id: provider,
    };
    let result = query.execute(&state.view()).expect("query resolves owner");

    assert_eq!(result, alice());
}

#[test]
fn pin_manifest_query_is_finalized_cursor_bound_and_authoritative() {
    use crate::smartcontracts::ValidSingularQuery;
    let mut state = make_state();
    let digest = default_digest();
    let record = PinManifestRecord::new(
        digest,
        default_root_cid(),
        default_chunker(),
        default_chunk_digest(),
        por_root_for_manifest(digest),
        default_content_length(),
        default_policy(),
        alice(),
        5,
        None,
        None,
        Metadata::default(),
    );
    state.world.pin_manifests.insert(digest, record.clone());
    let header = block_header();
    let block_hash = iroha_crypto::HashOf::new(&header);
    let block_hash_bytes = *block_hash.as_ref();
    state.push_block_hash_for_testing(block_hash);

    let result = FindSorafsPinManifest::new(digest, None)
        .execute(&state.view())
        .expect("finalized pin-manifest query");
    assert_eq!(result.manifest, record);
    assert_eq!(result.finalized_cursor.height, 1);
    assert_eq!(result.finalized_cursor.block_hash, block_hash_bytes);

    let stale = PinManifestFinalizedCursorV1 {
        height: 1,
        block_hash: [0xED; 32],
    };
    assert_eq!(
        FindSorafsPinManifest::new(digest, Some(stale)).execute(&state.view()),
        Err(QueryExecutionFail::Expired)
    );
    assert_eq!(
        FindSorafsPinManifest::new(ManifestDigest::new([0xEF; 32]), None).execute(&state.view()),
        Err(QueryExecutionFail::Find(FindError::SorafsPinManifest(
            ManifestDigest::new([0xEF; 32])
        )))
    );
}

#[test]
fn repair_report_payload_boundary_is_shared_and_rejection_is_atomic() {
    let mut state = make_state();
    let provider = ProviderId::new([0xC7; 32]);
    let authority = alice();
    let source_identity = [0xC8; 32];
    grant_repair_operator(&mut state, &authority, provider);
    let report = repair_report(
        "REP-PAYLOAD-BOUNDARY",
        provider,
        [0xC9; 32],
        &authority,
        2_000,
    );
    let (largest_accepted, first_rejected) = repair_report_payloads_at_ledger_boundary(&report);

    decode_repair_payload::<RepairReportV1>(&largest_accepted, "repair report")
        .expect("largest in-bound canonical report passes the native decoder");
    let decode_error = decode_repair_payload::<RepairReportV1>(&first_rejected, "repair report")
        .expect_err("first out-of-bound canonical report fails the native decoder");
    let decode_message = smart_contract_error_message(&decode_error);
    assert!(
        decode_message.contains("payload length"),
        "unexpected boundary decode error: {decode_error:?}"
    );

    let error = transact_repair(&mut state, 1, 2_000_000, |transaction| {
        SubmitSorafsRepairTask::new(source_identity, first_rejected.clone())
            .execute(&authority, transaction)
    })
    .expect_err("oversized canonical report must not mutate repair state");
    let error_message = smart_contract_error_message(&error);
    assert!(
        error_message.contains("payload length"),
        "unexpected oversized report error: {error:?}"
    );
    {
        let view = state.view();
        let world = view.world();
        assert!(
            read_repair_status(world)
                .expect("read repair status")
                .is_none()
        );
        assert!(
            read_repair_source_binding(world, source_identity)
                .expect("read repair source binding")
                .is_none()
        );
        assert!(
            read_repair_task(world, &report.ticket_id.0)
                .expect("read repair task")
                .is_none()
        );
        assert!(
            read_repair_event_journal_head(world)
                .expect("read repair event journal")
                .is_none()
        );
    }

    transact_repair(&mut state, 1, 2_000_000, |transaction| {
        SubmitSorafsRepairTask::new(source_identity, largest_accepted.clone())
            .execute(&authority, transaction)
    })
    .expect("largest in-bound canonical report commits");
    let view = state.view();
    let world = view.world();
    let status = read_repair_status(world)
        .expect("read committed repair status")
        .expect("repair status exists");
    assert_eq!(status.tasks, 1);
    let task = read_repair_task(world, &report.ticket_id.0)
        .expect("read committed repair task")
        .expect("repair task exists");
    assert_eq!(task.canonical_report, largest_accepted);
    assert_eq!(
        read_repair_source_binding(world, source_identity)
            .expect("read committed source binding")
            .expect("source binding exists")
            .task_id,
        task.task_id
    );
    assert_eq!(
        read_repair_event_journal_head(world)
            .expect("read committed repair journal")
            .expect("repair journal exists")
            .last_sequence,
        1
    );
}

#[test]
fn repair_ledger_prevents_split_brain_and_duplicate_terminal_outcomes() {
    let mut state = make_state();
    let provider = ProviderId::new([0xD1; 32]);
    grant_repair_operator(&mut state, &alice(), provider);
    grant_repair_operator(&mut state, &bob(), provider);
    let report = repair_report("REP-CHAIN-1", provider, [0xD2; 32], &alice(), 2_000);
    let report_payload = to_bytes(&report).expect("encode repair report");
    let source_identity = [0xD3; 32];
    let first_header = repair_block_header(1, 2_000_000);
    let first_hash = iroha_crypto::HashOf::new(&first_header);
    let first_hash_bytes = *first_hash.as_ref();

    {
        let mut block = state.block(first_header.clone());
        let mut transaction = block.transaction();
        SubmitSorafsRepairTask::new(source_identity, report_payload.clone())
            .execute(&alice(), &mut transaction)
            .expect("submit repair task");
        SubmitSorafsRepairTask::new(source_identity, report_payload.clone())
            .execute(&alice(), &mut transaction)
            .expect("exact source replay is idempotent");

        let conflicting_report =
            repair_report("REP-CHAIN-CONFLICT", provider, [0xD2; 32], &alice(), 2_000);
        let conflict = SubmitSorafsRepairTask::new(
            source_identity,
            to_bytes(&conflicting_report).expect("encode conflicting report"),
        )
        .execute(&alice(), &mut transaction)
        .expect_err("source identity cannot bind a different report");
        assert!(smart_contract_error_message(&conflict).contains("different canonical report"));

        ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            1,
            SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
                lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
                idempotency_key: "claim-alice".to_owned(),
            }),
        )
        .execute(&alice(), &mut transaction)
        .expect("first worker claims task");
        let competing_claim = ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            2,
            SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
                lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
                idempotency_key: "claim-bob-early".to_owned(),
            }),
        )
        .execute(&bob(), &mut transaction)
        .expect_err("second worker cannot claim an unexpired lease");
        assert!(smart_contract_error_message(&competing_claim).contains("lease is held"));

        transaction.apply();
        block.commit().expect("commit first repair block");
    }
    state.push_block_hash_for_testing(first_hash);

    let second_header = repair_block_header(2, 2_001_000);
    let second_hash = iroha_crypto::HashOf::new(&second_header);
    let second_hash_bytes = *second_hash.as_ref();
    {
        let mut block = state.block(second_header.clone());
        let mut transaction = block.transaction();
        ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            2,
            SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
                lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
                idempotency_key: "claim-bob-expired".to_owned(),
            }),
        )
        .execute(&bob(), &mut transaction)
        .expect("expired lease can be reclaimed exactly once");

        let stale_terminal = ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            3,
            SorafsRepairTaskActionV1::Complete(SorafsRepairCompleteV1 {
                lease_generation: 1,
                evidence_digest: [0xD4; 32],
                idempotency_key: "complete-stale".to_owned(),
            }),
        )
        .execute(&alice(), &mut transaction)
        .expect_err("old lease owner cannot finalize after reclaim");
        let stale_terminal_message = smart_contract_error_message(&stale_terminal);
        assert!(
            stale_terminal_message.contains("different account")
                || stale_terminal_message.contains("generation mismatch")
        );

        let completion = ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            3,
            SorafsRepairTaskActionV1::Complete(SorafsRepairCompleteV1 {
                lease_generation: 2,
                evidence_digest: [0xD5; 32],
                idempotency_key: "complete-bob".to_owned(),
            }),
        );
        completion
            .clone()
            .execute(&bob(), &mut transaction)
            .expect("current lease owner completes task");
        completion
            .execute(&bob(), &mut transaction)
            .expect("exact terminal replay is idempotent");

        let reused_key = ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            3,
            SorafsRepairTaskActionV1::Fail(SorafsRepairFailV1 {
                lease_generation: 2,
                failure_digest: [0xD6; 32],
                idempotency_key: "complete-bob".to_owned(),
            }),
        )
        .execute(&bob(), &mut transaction)
        .expect_err("same idempotency key cannot authorize a different terminal");
        assert!(smart_contract_error_message(&reused_key).contains("different action"));

        let second_terminal = ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            4,
            SorafsRepairTaskActionV1::Fail(SorafsRepairFailV1 {
                lease_generation: 2,
                failure_digest: [0xD7; 32],
                idempotency_key: "fail-after-complete".to_owned(),
            }),
        )
        .execute(&bob(), &mut transaction)
        .expect_err("a task has exactly one terminal outcome");
        assert!(smart_contract_error_message(&second_terminal).contains("terminal outcome"));

        transaction.apply();
        block.commit().expect("commit second repair block");
    }
    state.push_block_hash_for_testing(second_hash);

    let view = state.view();
    let task = FindSorafsRepairTask::new(report.ticket_id.0.clone(), None)
        .execute(&view)
        .expect("typed finalized task query");
    assert_eq!(task.task.revision, 4);
    assert!(matches!(
        task.task.terminal_outcome,
        Some(RepairLedgerTerminalOutcomeV1 {
            kind: RepairLedgerTerminalKindV1::Completed(_),
            lease_generation: 2,
            ..
        })
    ));
    assert_eq!(task.finalized_cursor.height, 2);
    assert_eq!(task.finalized_cursor.block_hash, second_hash_bytes);
    let status = FindSorafsRepairStatus::new(Some(task.finalized_cursor))
        .execute(&view)
        .expect("typed finalized status query");
    assert_eq!(status.status.tasks, 1);
    assert_eq!(status.status.terminal_outcomes, 1);
    assert_eq!(status.status.completed, 1);
    assert_eq!(status.status.leased_tasks, 0);

    let first_event_page = FindSorafsRepairEvents::new(Some(task.finalized_cursor), None, 2)
        .execute(&view)
        .expect("first finalized repair event page");
    assert_eq!(first_event_page.events.len(), 2);
    assert!(first_event_page.has_more);
    assert_eq!(
        first_event_page
            .events
            .iter()
            .map(|event| (event.sequence, event.block_height, event.event_index))
            .collect::<Vec<_>>(),
        vec![(1, 1, 0), (2, 1, 1)]
    );
    assert!(
        first_event_page
            .events
            .iter()
            .all(|event| event.block_hash == first_hash_bytes)
    );
    let event_cursor = first_event_page
        .next_after
        .expect("first event page has continuation cursor");
    assert_eq!(
        event_cursor,
        first_event_page
            .events
            .last()
            .expect("first event page is non-empty")
            .cursor()
    );
    let second_event_page =
        FindSorafsRepairEvents::new(Some(task.finalized_cursor), Some(event_cursor), 2)
            .execute(&view)
            .expect("second finalized repair event page");
    assert_eq!(second_event_page.events.len(), 2);
    assert!(!second_event_page.has_more);
    assert_eq!(
        second_event_page
            .events
            .iter()
            .map(|event| (event.sequence, event.block_height, event.event_index))
            .collect::<Vec<_>>(),
        vec![(3, 2, 0), (4, 2, 1)]
    );
    assert!(
        second_event_page
            .events
            .iter()
            .all(|event| event.block_hash == second_hash_bytes)
    );
    assert_eq!(
        second_event_page.events[1].event.kind,
        SorafsRepairLedgerEventKind::Completed
    );

    let task_page = FindSorafsRepairTasks::new(Some(task.finalized_cursor), None, 1)
        .execute(&view)
        .expect("bounded repair task page");
    assert_eq!(task_page.tasks, vec![task.task.clone()]);
    assert!(!task_page.has_more);

    let mut stale_anchor = task.finalized_cursor;
    stale_anchor.height = 1;
    assert_eq!(
        FindSorafsRepairStatus::new(Some(stale_anchor)).execute(&view),
        Err(QueryExecutionFail::Expired)
    );
    let mut tampered_event_cursor = event_cursor;
    tampered_event_cursor.block_hash[0] ^= 0xFF;
    assert_eq!(
        FindSorafsRepairEvents::new(Some(task.finalized_cursor), Some(tampered_event_cursor), 1,)
            .execute(&view),
        Err(QueryExecutionFail::Expired)
    );
    for limit in [0, REPAIR_QUERY_MAX_ITEMS_V1 + 1] {
        assert!(matches!(
            FindSorafsRepairTasks::new(None, None, limit).execute(&view),
            Err(QueryExecutionFail::Conversion(_))
        ));
        assert!(matches!(
            FindSorafsRepairEvents::new(None, None, limit).execute(&view),
            Err(QueryExecutionFail::Conversion(_))
        ));
    }
}

#[test]
fn repair_status_and_task_queries_prove_a_clean_empty_ledger() {
    let mut state = make_state();
    transact_repair(&mut state, 1, 1_000, |_| Ok(())).expect("commit empty finalized block");
    let view = state.view();

    let status = FindSorafsRepairStatus::new(None)
        .execute(&view)
        .expect("clean repair ledger status");
    assert_eq!(status.status, RepairLedgerStatusV1::default());
    let page = FindSorafsRepairTasks::new(Some(status.finalized_cursor), None, 10)
        .execute(&view)
        .expect("clean empty repair task page");
    assert_eq!(page.finalized_cursor, status.finalized_cursor);
    assert!(page.tasks.is_empty());
    assert!(!page.has_more);
    assert_eq!(page.next_after_task_id, None);
}

#[test]
fn absent_repair_status_rejects_every_orphaned_namespace() {
    let orphan_keys = [
        repair_task_key("REP-ORPHAN-TASK"),
        repair_source_key([0x91; 32]),
        repair_event_key(1),
        repair_event_journal_head_key().clone(),
    ];
    for (index, orphan_key) in orphan_keys.into_iter().enumerate() {
        let mut state = make_state();
        transact_repair(
            &mut state,
            1,
            2_000 + u64::try_from(index).expect("index fits u64"),
            |transaction| {
                transaction
                    .world
                    .smart_contract_state
                    .insert(orphan_key, vec![0xFF]);
                Ok(())
            },
        )
        .expect("commit orphaned repair state");
        let view = state.view();
        assert!(matches!(
            FindSorafsRepairStatus::new(None).execute(&view),
            Err(QueryExecutionFail::Conversion(_))
        ));
        assert!(matches!(
            FindSorafsRepairTasks::new(None, None, 10).execute(&view),
            Err(QueryExecutionFail::Conversion(_))
        ));
    }
}

#[test]
fn revoked_lease_owner_cannot_mutate_and_authorized_worker_reclaims_immediately() {
    let mut state = make_state();
    let provider = ProviderId::new([0xB1; 32]);
    grant_repair_operator(&mut state, &alice(), provider);
    grant_repair_operator(&mut state, &bob(), provider);
    let report = repair_report("REP-REVOKE-1", provider, [0xB2; 32], &alice(), 7_000);
    let report_payload = to_bytes(&report).expect("encode revoked-worker repair report");
    let claim = ApplySorafsRepairTaskAction::new(
        report.ticket_id.0.clone(),
        1,
        SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
            lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
            idempotency_key: "claim-before-revocation".to_owned(),
        }),
    );
    transact_repair(&mut state, 1, 7_000_000, |transaction| {
        SubmitSorafsRepairTask::new([0xB3; 32], report_payload).execute(&alice(), transaction)?;
        claim.clone().execute(&alice(), transaction)
    })
    .expect("commit initial repair lease");

    revoke_repair_operator(&mut state, &alice(), provider);
    transact_repair(&mut state, 2, 7_000_500, |transaction| {
        claim
            .execute(&alice(), transaction)
            .expect("exact pre-revocation claim replay remains a no-op");

        let revoked_renewal = ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            2,
            SorafsRepairTaskActionV1::Renew(SorafsRepairRenewV1 {
                lease_generation: 1,
                lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
                idempotency_key: "revoked-renewal".to_owned(),
            }),
        )
        .execute(&alice(), transaction)
        .expect_err("revoked lease owner cannot renew");
        assert!(smart_contract_error_message(&revoked_renewal).contains("current provider-scoped"));

        let revoked_terminal = ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            2,
            SorafsRepairTaskActionV1::Complete(SorafsRepairCompleteV1 {
                lease_generation: 1,
                evidence_digest: [0xB4; 32],
                idempotency_key: "revoked-completion".to_owned(),
            }),
        )
        .execute(&alice(), transaction)
        .expect_err("revoked lease owner cannot commit a terminal outcome");
        assert!(
            smart_contract_error_message(&revoked_terminal).contains("current provider-scoped")
        );
        let revoked_slash = ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            2,
            SorafsRepairTaskActionV1::Escalate(SorafsRepairEscalateV1 {
                lease_generation: 1,
                slash_proposal_payload: vec![0xFF],
                idempotency_key: "revoked-escalation".to_owned(),
            }),
        )
        .execute(&alice(), transaction)
        .expect_err("revoked lease owner cannot commit a slash proposal");
        assert!(smart_contract_error_message(&revoked_slash).contains("current provider-scoped"));

        ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            2,
            SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
                lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
                idempotency_key: "authorized-reclaim".to_owned(),
            }),
        )
        .execute(&bob(), transaction)
        .expect("authorized worker reclaims revoked owner's unexpired lease");

        let revoked_after_reclaim = ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            3,
            SorafsRepairTaskActionV1::Fail(SorafsRepairFailV1 {
                lease_generation: 1,
                failure_digest: [0xB5; 32],
                idempotency_key: "revoked-failure".to_owned(),
            }),
        )
        .execute(&alice(), transaction)
        .expect_err("revoked former owner cannot race the replacement");
        assert!(
            smart_contract_error_message(&revoked_after_reclaim)
                .contains("current provider-scoped")
        );

        let completion = ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            3,
            SorafsRepairTaskActionV1::Complete(SorafsRepairCompleteV1 {
                lease_generation: 2,
                evidence_digest: [0xB6; 32],
                idempotency_key: "replacement-completion".to_owned(),
            }),
        );
        completion
            .clone()
            .execute(&bob(), transaction)
            .expect("replacement commits the single terminal outcome");
        completion
            .execute(&bob(), transaction)
            .expect("replacement terminal replay is idempotent");
        let duplicate_terminal = ApplySorafsRepairTaskAction::new(
            report.ticket_id.0.clone(),
            4,
            SorafsRepairTaskActionV1::Fail(SorafsRepairFailV1 {
                lease_generation: 2,
                failure_digest: [0xB7; 32],
                idempotency_key: "replacement-second-terminal".to_owned(),
            }),
        )
        .execute(&bob(), transaction)
        .expect_err("replacement cannot commit a second terminal outcome");
        assert!(smart_contract_error_message(&duplicate_terminal).contains("terminal outcome"));
        Ok(())
    })
    .expect("commit permission-revocation takeover");

    let view = state.view();
    let task = FindSorafsRepairTask::new(report.ticket_id.0, None)
        .execute(&view)
        .expect("query revoked-worker repair task");
    assert_eq!(task.task.revision, 4);
    assert!(matches!(
        task.task.terminal_outcome,
        Some(RepairLedgerTerminalOutcomeV1 {
            kind: RepairLedgerTerminalKindV1::Completed(_),
            lease_generation: 2,
            ref finalized_by,
            ..
        }) if finalized_by == &bob()
    ));
    let events = FindSorafsRepairEvents::new(Some(task.finalized_cursor), None, 10)
        .execute(&view)
        .expect("query permission-revocation event journal");
    assert_eq!(
        events
            .events
            .iter()
            .map(|event| (event.event.kind, event.event.authority.clone()))
            .collect::<Vec<_>>(),
        vec![
            (SorafsRepairLedgerEventKind::TaskSubmitted, alice()),
            (SorafsRepairLedgerEventKind::LeaseClaimed, alice()),
            (SorafsRepairLedgerEventKind::LeaseClaimed, bob()),
            (SorafsRepairLedgerEventKind::Completed, bob()),
        ],
        "replays and rejected revoked-worker mutations must not create journal events"
    );
}

#[test]
fn repair_task_pages_are_deterministic_and_exclusive() {
    let mut state = make_state();
    let provider = ProviderId::new([0xC1; 32]);
    grant_repair_operator(&mut state, &alice(), provider);
    let fixtures = [
        ("REP-PAGE-1", [0x31; 32], [0x41; 32]),
        ("REP-PAGE-2", [0x32; 32], [0x42; 32]),
        ("REP-PAGE-3", [0x33; 32], [0x43; 32]),
    ];
    transact_repair(&mut state, 1, 5_000_000, |transaction| {
        for (ticket_id, source_identity, manifest_digest) in fixtures {
            let report = repair_report(ticket_id, provider, manifest_digest, &alice(), 5_000);
            SubmitSorafsRepairTask::new(
                source_identity,
                to_bytes(&report).expect("encode paginated repair report"),
            )
            .execute(&alice(), transaction)?;
        }
        Ok(())
    })
    .expect("commit paginated repair tasks");

    let view = state.view();
    let first = FindSorafsRepairTasks::new(None, None, 1)
        .execute(&view)
        .expect("first repair task page");
    let anchor = first.finalized_cursor;
    let mut page = first;
    let mut tasks = Vec::new();
    loop {
        let expected_after = page.tasks.last().map(|task| task.task_id);
        let next_after = page.next_after_task_id;
        tasks.extend(page.tasks);
        let Some(after) = next_after else {
            assert!(!page.has_more);
            break;
        };
        assert!(page.has_more);
        assert_eq!(Some(after), expected_after);
        page = FindSorafsRepairTasks::new(Some(anchor), Some(after), 1)
            .execute(&view)
            .expect("continued repair task page");
        assert_eq!(page.finalized_cursor, anchor);
    }
    assert_eq!(tasks.len(), fixtures.len());
    assert!(
        tasks
            .windows(2)
            .all(|pair| pair[0].task_id < pair[1].task_id),
        "repair task pages must follow immutable task-id order"
    );
    let expected = fixtures
        .into_iter()
        .map(|(_, source_identity, _)| sorafs_repair_task_id_v1(source_identity))
        .collect::<BTreeSet<_>>();
    assert_eq!(
        tasks
            .iter()
            .map(|task| task.task_id)
            .collect::<BTreeSet<_>>(),
        expected
    );
    let events = FindSorafsRepairEvents::new(Some(anchor), None, 10)
        .execute(&view)
        .expect("query task-submission events");
    assert_eq!(events.events.len(), fixtures.len());
    assert!(
        events
            .events
            .iter()
            .all(|event| event.event.kind == SorafsRepairLedgerEventKind::TaskSubmitted)
    );
}

#[test]
fn repair_task_byte_budget_returns_stable_continuation_cursor() {
    const TASK_COUNT: usize = 300;
    const EVIDENCE_PADDING_BYTES: usize = 30 * 1024;

    let mut state = make_state();
    let provider = ProviderId::new([0xC2; 32]);
    grant_repair_operator(&mut state, &alice(), provider);
    let evidence_json = format!(r#"{{"padding":"{}"}}"#, "x".repeat(EVIDENCE_PADDING_BYTES));
    transact_repair(&mut state, 1, 6_000_000, |transaction| {
        for index in 0..TASK_COUNT {
            let sequence = u16::try_from(index + 1).expect("bounded repair fixture sequence");
            let mut source_identity = [0u8; 32];
            source_identity[..2].copy_from_slice(&sequence.to_be_bytes());
            let mut manifest_digest = [0xC3; 32];
            manifest_digest[..2].copy_from_slice(&sequence.to_be_bytes());
            let mut report = repair_report(
                &format!("REP-BYTE-{sequence:03}"),
                provider,
                manifest_digest,
                &alice(),
                6_000,
            );
            report.evidence.evidence_json = Some(evidence_json.clone());
            let report_payload = to_bytes(&report).expect("encode large repair report");
            assert!(
                report_payload.len() <= REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1,
                "large repair fixture must remain an admissible bounded payload"
            );
            SubmitSorafsRepairTask::new(source_identity, report_payload)
                .execute(&alice(), transaction)?;
        }
        Ok(())
    })
    .expect("commit large repair task index");

    let view = state.view();
    let first = FindSorafsRepairTasks::new(None, None, REPAIR_QUERY_MAX_ITEMS_V1)
        .execute(&view)
        .expect("query byte-bounded repair task page");
    assert!(first.has_more);
    assert!(first.tasks.len() < TASK_COUNT);
    let after = first
        .next_after_task_id
        .expect("byte-bounded task page has continuation cursor");
    assert_eq!(
        after,
        first
            .tasks
            .last()
            .expect("byte-bounded task page is non-empty")
            .task_id
    );
    let second = FindSorafsRepairTasks::new(
        Some(first.finalized_cursor),
        Some(after),
        REPAIR_QUERY_MAX_ITEMS_V1,
    )
    .execute(&view)
    .expect("continue byte-bounded repair task page");
    assert!(!second.has_more);
    assert_eq!(second.finalized_cursor, first.finalized_cursor);
    let mut task_ids = first
        .tasks
        .iter()
        .map(|task| task.task_id)
        .collect::<Vec<_>>();
    task_ids.extend(second.tasks.iter().map(|task| task.task_id));
    assert_eq!(task_ids.len(), TASK_COUNT);
    assert!(
        task_ids.windows(2).all(|pair| pair[0] < pair[1]),
        "byte-budget continuation must preserve strict task-id order"
    );
}

#[test]
fn repair_committed_event_queries_fail_closed_on_corrupt_journals() {
    let missing_head =
        committed_repair_fixture("REP-CORRUPT-HEAD", [0x61; 32], |_, transaction| {
            transaction
                .world
                .smart_contract_state
                .remove(repair_event_journal_head_key().clone());
            Ok(())
        });
    assert!(matches!(
        FindSorafsRepairEvents::new(None, None, 10).execute(&missing_head.view()),
        Err(QueryExecutionFail::Conversion(_))
    ));

    let malformed_event =
        committed_repair_fixture("REP-CORRUPT-BYTES", [0x62; 32], |_, transaction| {
            transaction
                .world
                .smart_contract_state
                .insert(repair_event_key(1), vec![0xFF; 16]);
            Ok(())
        });
    assert!(matches!(
        FindSorafsRepairEvents::new(None, None, 10).execute(&malformed_event.view()),
        Err(QueryExecutionFail::Conversion(_))
    ));

    let orphan_event =
        committed_repair_fixture("REP-CORRUPT-ORPHAN", [0x63; 32], |_, transaction| {
            let mut orphan = read_repair_persisted_event(transaction.world(), 1)?
                .expect("initial repair event exists");
            orphan.sequence = 2;
            orphan.event_index = 1;
            transaction.world.smart_contract_state.insert(
                repair_event_key(2),
                encode_repair_state(&orphan, "orphan repair event")?,
            );
            Ok(())
        });
    assert!(matches!(
        FindSorafsRepairEvents::new(None, None, 10).execute(&orphan_event.view()),
        Err(QueryExecutionFail::Conversion(_))
    ));

    let orphan_task = committed_repair_fixture("REP-CORRUPT-TASK", [0x64; 32], |_, transaction| {
        let mut orphan = read_repair_persisted_event(transaction.world(), 1)?
            .expect("initial repair event exists");
        orphan.event.ticket_id = "REP-MISSING-TASK".to_owned();
        transaction.world.smart_contract_state.insert(
            repair_event_key(1),
            encode_repair_state(&orphan, "orphan-task repair event")?,
        );
        Ok(())
    });
    assert!(matches!(
        FindSorafsRepairEvents::new(None, None, 10).execute(&orphan_task.view()),
        Err(QueryExecutionFail::Conversion(_))
    ));

    let missing_middle =
        committed_repair_fixture("REP-CORRUPT-GAP", [0x65; 32], |report, transaction| {
            ApplySorafsRepairTaskAction::new(
                report.ticket_id.0.clone(),
                1,
                SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
                    lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
                    idempotency_key: "gap-claim".to_owned(),
                }),
            )
            .execute(&alice(), transaction)?;
            ApplySorafsRepairTaskAction::new(
                report.ticket_id.0.clone(),
                2,
                SorafsRepairTaskActionV1::Renew(SorafsRepairRenewV1 {
                    lease_generation: 1,
                    lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
                    idempotency_key: "gap-renew".to_owned(),
                }),
            )
            .execute(&alice(), transaction)?;
            transaction
                .world
                .smart_contract_state
                .remove(repair_event_key(2));
            Ok(())
        });
    assert!(matches!(
        FindSorafsRepairEvents::new(None, None, 10).execute(&missing_middle.view()),
        Err(QueryExecutionFail::Conversion(_))
    ));

    let nonfinalized =
        committed_repair_fixture("REP-CORRUPT-HEIGHT", [0x66; 32], |_, transaction| {
            let mut event = read_repair_persisted_event(transaction.world(), 1)?
                .expect("initial repair event exists");
            event.target_block_height = 2;
            let mut head = read_repair_event_journal_head(transaction.world())?
                .expect("repair event head exists");
            head.last_target_block_height = 2;
            transaction.world.smart_contract_state.insert(
                repair_event_key(1),
                encode_repair_state(&event, "non-finalized repair event")?,
            );
            transaction.world.smart_contract_state.insert(
                repair_event_journal_head_key().clone(),
                encode_repair_state(&head, "non-finalized repair event head")?,
            );
            Ok(())
        });
    assert!(matches!(
        FindSorafsRepairEvents::new(None, None, 10).execute(&nonfinalized.view()),
        Err(QueryExecutionFail::Conversion(_))
    ));
}

#[test]
fn repair_query_resource_and_encoded_budget_guards_fail_closed() {
    let oversized_record =
        committed_repair_fixture("REP-BUDGET-STATE", [0x67; 32], |_, transaction| {
            transaction.world.smart_contract_state.insert(
                repair_source_key([0x67; 32]),
                vec![0xFF; REPAIR_STATE_MAX_BYTES_V1 + 1],
            );
            Ok(())
        });
    assert!(matches!(
        FindSorafsRepairTasks::new(None, None, 1).execute(&oversized_record.view()),
        Err(QueryExecutionFail::Conversion(_))
    ));

    let mut inspected_records = 3usize;
    assert!(
        charge_repair_query_inspected_records(
            &mut inspected_records,
            1,
            3,
            "adversarial sparse repair projection",
        )
        .is_err()
    );
    let mut state_read_bytes = REPAIR_QUERY_MAX_EVENT_STATE_READ_BYTES_V1;
    assert!(
        charge_repair_query_state_bytes(
            &mut state_read_bytes,
            1,
            REPAIR_QUERY_MAX_EVENT_STATE_READ_BYTES_V1,
            "adversarial repair projection",
        )
        .is_err()
    );

    let state = committed_repair_fixture("REP-BUDGET-PAGE", [0x68; 32], |_, _| Ok(()));
    let view = state.view();
    let finalized_task = FindSorafsRepairTask::new("REP-BUDGET-PAGE".to_owned(), None)
        .execute(&view)
        .expect("query repair budget fixture task");
    let mut oversized_task = finalized_task.task;
    oversized_task.canonical_report = vec![0xA5; REPAIR_QUERY_MAX_TASK_PAGE_BYTES_V1 + 1];
    let oversized_task_page = RepairLedgerTaskPageV1 {
        finalized_cursor: finalized_task.finalized_cursor,
        tasks: vec![oversized_task],
        has_more: false,
        next_after_task_id: None,
    };
    assert!(
        ensure_repair_query_encoded_budget(
            &oversized_task_page,
            REPAIR_QUERY_MAX_TASK_PAGE_BYTES_V1,
            "adversarial repair task page",
        )
        .is_err()
    );

    let event_page = FindSorafsRepairEvents::new(Some(finalized_task.finalized_cursor), None, 1)
        .execute(&view)
        .expect("query repair budget fixture event");
    let event = event_page
        .events
        .into_iter()
        .next()
        .expect("repair budget fixture has one event");
    let mut oversized_event = event;
    oversized_event.event.ticket_id = "x".repeat(REPAIR_QUERY_MAX_EVENT_PAGE_BYTES_V1 + 1);
    let oversized_event_page = RepairFinalizedEventPageV1 {
        finalized_cursor: finalized_task.finalized_cursor,
        events: vec![oversized_event],
        has_more: false,
        next_after: None,
    };
    assert!(
        ensure_repair_query_encoded_budget(
            &oversized_event_page,
            REPAIR_QUERY_MAX_EVENT_PAGE_BYTES_V1,
            "adversarial repair event page",
        )
        .is_err()
    );
}

#[test]
fn repair_escalation_and_provider_appeal_are_atomic_and_idempotent() {
    let mut state = make_state();
    let provider = ProviderId::new([0xE1; 32]);
    grant_repair_operator(&mut state, &alice(), provider);
    state.world.provider_owners.insert(provider, bob());
    let report = repair_report("REP-SLASH-1", provider, [0xE2; 32], &alice(), 3_000);
    let header = repair_block_header(1, 3_000_000);
    let block_hash = iroha_crypto::HashOf::new(&header);
    let mut block = state.block(header);
    let mut transaction = block.transaction();

    SubmitSorafsRepairTask::new([0xE3; 32], to_bytes(&report).expect("encode repair report"))
        .execute(&alice(), &mut transaction)
        .expect("submit repair task");
    ApplySorafsRepairTaskAction::new(
        report.ticket_id.0.clone(),
        1,
        SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
            lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
            idempotency_key: "claim-slash".to_owned(),
        }),
    )
    .execute(&alice(), &mut transaction)
    .expect("claim repair task");
    let slash = RepairSlashProposalV1 {
        version: REPAIR_SLASH_PROPOSAL_VERSION_V1,
        ticket_id: report.ticket_id.clone(),
        provider_id: *provider.as_bytes(),
        manifest_digest: report.evidence.manifest_digest,
        auditor_account: report.auditor_account.clone(),
        proposed_penalty: "0.000001".parse().expect("valid XOR quantity"),
        submitted_at_unix: report.submitted_at_unix,
        rationale: "repair SLA failed".to_owned(),
        approval: None,
    };
    ApplySorafsRepairTaskAction::new(
        report.ticket_id.0.clone(),
        2,
        SorafsRepairTaskActionV1::Escalate(SorafsRepairEscalateV1 {
            lease_generation: 1,
            slash_proposal_payload: to_bytes(&slash).expect("encode slash proposal"),
            idempotency_key: "escalate-1".to_owned(),
        }),
    )
    .execute(&alice(), &mut transaction)
    .expect("slash proposal and terminal escalation commit atomically");

    let appeal = SubmitSorafsRepairAppeal::new(
        report.ticket_id.0.clone(),
        3,
        [0xE4; 32],
        "provider counter-evidence".to_owned(),
        "appeal-1".to_owned(),
    );
    appeal
        .clone()
        .execute(&bob(), &mut transaction)
        .expect("provider owner appeals committed slash");
    appeal
        .execute(&bob(), &mut transaction)
        .expect("exact appeal replay is idempotent");

    let conflicting_replay = SubmitSorafsRepairAppeal::new(
        report.ticket_id.0.clone(),
        3,
        [0xE5; 32],
        "different evidence".to_owned(),
        "appeal-1".to_owned(),
    )
    .execute(&bob(), &mut transaction)
    .expect_err("appeal idempotency key cannot be rebound");
    assert!(smart_contract_error_message(&conflicting_replay).contains("different action"));
    let duplicate_appeal = SubmitSorafsRepairAppeal::new(
        report.ticket_id.0.clone(),
        4,
        [0xE6; 32],
        "second appeal".to_owned(),
        "appeal-2".to_owned(),
    )
    .execute(&bob(), &mut transaction)
    .expect_err("slash proposal permits only one appeal");
    assert!(smart_contract_error_message(&duplicate_appeal).contains("single appeal"));

    transaction.apply();
    block.commit().expect("commit repair escalation block");
    state.push_block_hash_for_testing(block_hash);

    let view = state.view();
    let task = FindSorafsRepairTask::new(report.ticket_id.0, None)
        .execute(&view)
        .expect("typed finalized task query");
    assert!(task.task.slash.is_some());
    assert!(task.task.appeal.is_some());
    assert!(matches!(
        task.task.terminal_outcome,
        Some(RepairLedgerTerminalOutcomeV1 {
            kind: RepairLedgerTerminalKindV1::Escalated(_),
            ..
        })
    ));
    let status = FindSorafsRepairStatus::new(Some(task.finalized_cursor))
        .execute(&view)
        .expect("typed finalized status query");
    assert_eq!(status.status.escalated, 1);
    assert_eq!(status.status.slash_proposals, 1);
    assert_eq!(status.status.appeals, 1);
    let events = FindSorafsRepairEvents::new(Some(task.finalized_cursor), None, 10)
        .execute(&view)
        .expect("query escalation event journal");
    assert_eq!(events.events.len(), 4, "exact replays emit no journal rows");
    assert_eq!(
        events
            .events
            .iter()
            .map(|event| event.event.kind)
            .collect::<Vec<_>>(),
        vec![
            SorafsRepairLedgerEventKind::TaskSubmitted,
            SorafsRepairLedgerEventKind::LeaseClaimed,
            SorafsRepairLedgerEventKind::Escalated,
            SorafsRepairLedgerEventKind::Appealed,
        ]
    );
}
