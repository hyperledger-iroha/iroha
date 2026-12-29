#[derive(Clone, Copy)]
enum SorafsPermissionCase {
    IssueReplicationOrder,
    CompleteReplicationOrder,
    SetPricingSchedule,
    UpsertProviderCredit,
}

fn assert_sorafs_permission_required(case: SorafsPermissionCase) {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let permission = match case {
        SorafsPermissionCase::IssueReplicationOrder => "CanIssueSorafsReplicationOrder",
        SorafsPermissionCase::CompleteReplicationOrder => "CanCompleteSorafsReplicationOrder",
        SorafsPermissionCase::SetPricingSchedule => "CanSetSorafsPricing",
        SorafsPermissionCase::UpsertProviderCredit => "CanUpsertSorafsProviderCredit",
    };
    remove_permission(&mut stx, permission);
    let err = match case {
        SorafsPermissionCase::IssueReplicationOrder => IssueReplicationOrder {
            order_id: ReplicationOrderId::new([0x44; 32]),
            order_payload: Vec::new(),
            issued_epoch: 1,
            deadline_epoch: 2,
        }
        .execute(&alice(), &mut stx),
        SorafsPermissionCase::CompleteReplicationOrder => completion_instruction(
            ReplicationOrderId::new([0x55; 32]),
            ProviderId::new([0x56; 32]),
            5,
            &alice(),
        )
        .execute(&alice(), &mut stx),
        SorafsPermissionCase::SetPricingSchedule => SetPricingSchedule {
            schedule: PricingScheduleRecord::launch_default(),
        }
        .execute(&alice(), &mut stx),
        SorafsPermissionCase::UpsertProviderCredit => UpsertProviderCredit {
            record: ProviderCreditRecord::new(
                ProviderId::new([0x77; 32]),
                xor_quantity_nanos(1),
                Quantity::zero(),
                Quantity::zero(),
                Quantity::zero(),
                1,
                1,
                Metadata::default(),
            ),
        }
        .execute(&alice(), &mut stx),
    }
    .expect_err("instruction without its SoraFS permission must fail");
    assert!(smart_contract_error_message(&err).contains(permission));
}

#[test]
fn issue_replication_order_requires_permission() {
    assert_sorafs_permission_required(SorafsPermissionCase::IssueReplicationOrder);
}

#[test]
fn complete_replication_order_requires_permission() {
    assert_sorafs_permission_required(SorafsPermissionCase::CompleteReplicationOrder);
}

#[test]
fn pricing_schedule_requires_permission() {
    assert_sorafs_permission_required(SorafsPermissionCase::SetPricingSchedule);
}

#[test]
fn provider_credit_requires_permission() {
    assert_sorafs_permission_required(SorafsPermissionCase::UpsertProviderCredit);
}

#[test]
fn issue_replication_order_stores_record() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x44; 32]);
    let providers = vec![
        ProviderId::new([0x11; 32]),
        ProviderId::new([0x12; 32]),
        ProviderId::new([0x13; 32]),
    ];
    let payload =
        issue_replication_order_fixture(&mut stx, order_id, &providers, &alice(), 3, 12, 32);

    let record = stx
        .world
        .replication_orders
        .get(&order_id)
        .expect("order stored");
    assert_eq!(record.manifest_digest, default_digest());
    assert_eq!(record.issued_epoch, 12);
    assert_eq!(record.deadline_epoch, 32);
    assert_eq!(record.issued_by, alice());
    assert_eq!(record.canonical_order, payload);
    assert!(matches!(record.status, ReplicationOrderStatus::Pending));

    let decoded = norito::decode_from_bytes::<ReplicationOrderV1>(&record.canonical_order)
        .expect("decode order");
    assert_eq!(decoded.order_id, *order_id.as_bytes());
}

#[test]
fn instruction_box_dispatches_replication_order_issue() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x54; 32]);
    let providers = vec![
        ProviderId::new([0x21; 32]),
        ProviderId::new([0x22; 32]),
        ProviderId::new([0x23; 32]),
    ];
    seed_provider_owners(&mut stx, &providers, &alice());
    let order_struct = replication_order_struct(order_id, default_digest(), &providers, 3);
    let payload = encode_replication_order(&order_struct);

    let instruction = InstructionBox::from(IssueReplicationOrder {
        order_id,
        order_payload: payload,
        issued_epoch: 12,
        deadline_epoch: 32,
    });
    instruction
        .execute(&alice(), &mut stx)
        .expect("instruction box should dispatch SoraFS replication orders");

    assert!(
        stx.world.replication_orders.get(&order_id).is_some(),
        "instruction box execution should store the replication order"
    );
}

#[test]
fn issue_replication_order_rejects_duplicates() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x55; 32]);
    let providers = vec![
        ProviderId::new([0x21; 32]),
        ProviderId::new([0x22; 32]),
        ProviderId::new([0x23; 32]),
    ];
    let payload =
        issue_replication_order_fixture(&mut stx, order_id, &providers, &alice(), 3, 20, 40);

    let duplicate = IssueReplicationOrder {
        order_id,
        order_payload: payload,
        issued_epoch: 21,
        deadline_epoch: 41,
    };
    let err = duplicate
        .execute(&alice(), &mut stx)
        .expect_err("duplicate order must fail");
    assert!(matches!(
        err,
        InstructionExecutionError::InvariantViolation(_)
    ));
}

#[test]
fn issue_replication_order_rejects_target_below_policy() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x66; 32]);
    let providers = vec![
        ProviderId::new([0x41; 32]),
        ProviderId::new([0x42; 32]),
        ProviderId::new([0x43; 32]),
    ];
    let mut order_struct = replication_order_struct(order_id, default_digest(), &providers, 3);
    order_struct.target_replicas = 2;
    let payload = encode_replication_order(&order_struct);
    let issue = IssueReplicationOrder {
        order_id,
        order_payload: payload,
        issued_epoch: 10,
        deadline_epoch: 20,
    };
    let err = issue
        .execute(&alice(), &mut stx)
        .expect_err("target replicas below policy should fail");

    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("target replicas"),
        "unexpected error message: {message}"
    );
}

#[test]
fn issue_replication_order_rejects_chunker_mismatch() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x67; 32]);
    let providers = vec![
        ProviderId::new([0x51; 32]),
        ProviderId::new([0x52; 32]),
        ProviderId::new([0x53; 32]),
    ];
    let mut order_struct = replication_order_struct(order_id, default_digest(), &providers, 3);
    order_struct.chunking_profile = "sorafs.sf2@2.0.0".to_owned();
    let payload = encode_replication_order(&order_struct);

    let issue = IssueReplicationOrder {
        order_id,
        order_payload: payload,
        issued_epoch: 15,
        deadline_epoch: 25,
    };
    let err = issue
        .execute(&alice(), &mut stx)
        .expect_err("chunking profile mismatch should fail");

    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("unknown chunker handle"),
        "unexpected error message: {message}"
    );
}

#[test]
fn issue_replication_order_rejects_noncanonical_unbound_and_oversized_payloads() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());
    let providers = vec![
        ProviderId::new([0x50; 32]),
        ProviderId::new([0x51; 32]),
        ProviderId::new([0x52; 32]),
    ];
    seed_provider_owners(&mut stx, &providers, &alice());

    let mismatch_id = ReplicationOrderId::new([0x68; 32]);
    let mut mismatch = replication_order_struct(mismatch_id, default_digest(), &providers, 3);
    mismatch.manifest_cid = manifest_fixture(0xBB).root_cid;
    let error = IssueReplicationOrder {
        order_id: mismatch_id,
        order_payload: encode_replication_order(&mismatch),
        issued_epoch: 5,
        deadline_epoch: 15,
    }
    .execute(&alice(), &mut stx)
    .expect_err("manifest CID must be bound to the digest");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("manifest CID does not match content root")
    ));

    let noncanonical_id = ReplicationOrderId::new([0x69; 32]);
    let noncanonical = replication_order_struct(noncanonical_id, default_digest(), &providers, 3);
    let noncanonical_bytes = {
        let _guard = norito::core::DecodeFlagsGuard::enter(0);
        norito::to_bytes(&noncanonical).expect("encode alternate-layout fixture")
    };
    let error = IssueReplicationOrder {
        order_id: noncanonical_id,
        order_payload: noncanonical_bytes,
        issued_epoch: 5,
        deadline_epoch: 15,
    }
    .execute(&alice(), &mut stx)
    .expect_err("alternate Norito layout must fail");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("canonical first-release Norito")
    ));

    let oversized_id = ReplicationOrderId::new([0x6A; 32]);
    let error = IssueReplicationOrder {
        order_id: oversized_id,
        order_payload: vec![0xA5; MAX_REPLICATION_ORDER_PAYLOAD_BYTES + 1],
        issued_epoch: 5,
        deadline_epoch: 15,
    }
    .execute(&alice(), &mut stx)
    .expect_err("oversized payload must fail before decode");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("expected 1..=")
    ));

    let allocation_bomb_id = ReplicationOrderId::new([0x6C; 32]);
    let mut allocation_bomb =
        replication_order_struct(allocation_bomb_id, default_digest(), &providers, 3);
    allocation_bomb.metadata.push(CapacityMetadataEntry {
        key: "bomb".to_owned(),
        value: "x".repeat(sorafs_manifest::capacity::MAX_CAPACITY_METADATA_VALUE_BYTES + 1),
    });
    let allocation_bomb = encode_replication_order(&allocation_bomb);
    assert!(allocation_bomb.len() <= MAX_REPLICATION_ORDER_PAYLOAD_BYTES);
    let error = IssueReplicationOrder {
        order_id: allocation_bomb_id,
        order_payload: allocation_bomb,
        issued_epoch: 5,
        deadline_epoch: 15,
    }
    .execute(&alice(), &mut stx)
    .expect_err("sequence allocation bomb must fail before semantic validation");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("replication order validation failed")
    ));

    assert_eq!(stx.world.replication_orders.iter().count(), 0);
}

#[test]
fn issue_replication_order_rejects_zero_length_epoch_window() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let error = IssueReplicationOrder {
        order_id: ReplicationOrderId::new([0x6B; 32]),
        order_payload: vec![1],
        issued_epoch: 5,
        deadline_epoch: 5,
    }
    .execute(&alice(), &mut stx)
    .expect_err("zero-length order epoch window must fail");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("must be greater than issued_epoch")
    ));
}

#[test]
fn issue_replication_order_requires_permission_after_manifest_setup() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    remove_permission(&mut stx, "CanIssueSorafsReplicationOrder");

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x47; 32]);
    let providers = vec![ProviderId::new([0x26; 32])];
    seed_provider_owners(&mut stx, &providers, &alice());

    let order_struct = replication_order_struct(order_id, default_digest(), &providers, 3);
    let payload = encode_replication_order(&order_struct);
    let issue = IssueReplicationOrder {
        order_id,
        order_payload: payload,
        issued_epoch: 22,
        deadline_epoch: 33,
    };

    let err = issue
        .execute(&alice(), &mut stx)
        .expect_err("missing permission must reject order issue");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(_))
    ));
}

#[test]
fn issue_replication_order_allows_registered_provider_owned_by_another_account() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x45; 32]);
    let providers = vec![
        ProviderId::new([0x24; 32]),
        ProviderId::new([0x25; 32]),
        ProviderId::new([0x26; 32]),
    ];
    issue_replication_order_fixture(&mut stx, order_id, &providers, &bob(), 3, 22, 33);
    assert!(matches!(
        stx.world
            .replication_orders
            .get(&order_id)
            .expect("order stored")
            .status,
        ReplicationOrderStatus::Pending
    ));
}

#[test]
fn issue_replication_order_rejects_missing_owner() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x46; 32]);
    let providers = vec![ProviderId::new([0x25; 32])];
    let order_struct = replication_order_struct(order_id, default_digest(), &providers, 3);
    let payload = encode_replication_order(&order_struct);
    let issue = IssueReplicationOrder {
        order_id,
        order_payload: payload,
        issued_epoch: 22,
        deadline_epoch: 33,
    };

    let err = issue
        .execute(&alice(), &mut stx)
        .expect_err("missing owner must reject order issue");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(_))
    ));
}

#[test]
fn complete_replication_order_updates_status() {
    let state = make_state_with_completion_anchor();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x77; 32]);
    let providers = vec![
        ProviderId::new([0x31; 32]),
        ProviderId::new([0x32; 32]),
        ProviderId::new([0x33; 32]),
        ProviderId::new([0x34; 32]),
    ];
    issue_replication_order_fixture(&mut stx, order_id, &providers, &alice(), 3, 30, 60);

    let complete = completion_instruction(order_id, providers[0], 45, &alice());
    complete
        .execute(&alice(), &mut stx)
        .expect("complete replication order");
    SetProviderIngestCompletionAuthority::new(
        providers[0],
        Some(completion_authority(&alice(), 1)),
        completion_authority(&alice(), 2),
    )
    .execute(&alice(), &mut stx)
    .expect("rotate completion authority after the retained completion");
    completion_instruction(order_id, providers[0], 45, &alice())
        .execute(&alice(), &mut stx)
        .expect("exact retained completion replay remains idempotent after policy rotation");
    let conflicting_replay = completion_instruction(order_id, providers[0], 46, &alice())
        .execute(&alice(), &mut stx)
        .expect_err("completion replay at a different epoch must fail");
    assert!(matches!(
        conflicting_replay,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("different retained completion context")
    ));

    let partial_record = stx
        .world
        .replication_orders
        .get(&order_id)
        .expect("order stored");
    assert_eq!(partial_record.provider_completions.len(), 1);
    assert_eq!(partial_record.status, ReplicationOrderStatus::Pending);

    completion_instruction(order_id, providers[1], 46, &alice())
        .execute(&alice(), &mut stx)
        .expect("second provider completion");
    assert_eq!(
        stx.world
            .replication_orders
            .get(&order_id)
            .expect("order stored")
            .status,
        ReplicationOrderStatus::Pending
    );
    completion_instruction(order_id, providers[2], 47, &alice())
        .execute(&alice(), &mut stx)
        .expect("target provider completion");
    let surplus_completion = completion_instruction(order_id, providers[3], 48, &alice())
        .execute(&alice(), &mut stx)
        .expect_err("completed redundancy target must reject surplus completion");
    assert!(matches!(
        surplus_completion,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("reached its redundancy target at epoch 47")
    ));

    let record = stx
        .world
        .replication_orders
        .get(&order_id)
        .expect("order stored");
    assert!(matches!(
        record.status,
        ReplicationOrderStatus::Completed(epoch) if epoch == 47
    ));
    assert_eq!(record.provider_completions.len(), 3);
}

#[test]
fn completion_revalidates_policy_assignment_and_finalized_anchor_at_commit() {
    let state = make_state_with_completion_anchor();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x7B; 32]);
    let original_provider = ProviderId::new([0x3A; 32]);
    let replacement_provider = ProviderId::new([0x3B; 32]);
    seed_provider_owners(&mut stx, &[replacement_provider], &alice());
    issue_replication_order_fixture(
        &mut stx,
        order_id,
        &[original_provider],
        &alice(),
        1,
        30,
        60,
    );

    let revision_one = completion_authority(&alice(), 1);
    let revision_two = completion_authority(&alice(), 2);
    let prepared_under_revision_one =
        completion_instruction(order_id, original_provider, 45, &alice());
    SetProviderIngestCompletionAuthority::new(original_provider, Some(revision_one), revision_two)
        .execute(&alice(), &mut stx)
        .expect("rotate original provider completion policy");
    let stale_policy = prepared_under_revision_one
        .execute(&alice(), &mut stx)
        .expect_err("completion prepared under the old policy must fail after rotation");
    assert!(matches!(
        stale_policy,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("completion authority")
    ));

    let prepared_before_reassignment =
        completion_instruction(order_id, original_provider, 45, &alice());
    ReviseReplicationOrderAssignments::new(
        order_id,
        1,
        2,
        vec![ReplicationAssignmentV1 {
            provider_id: *replacement_provider.as_bytes(),
            slice_gib: 512,
            lane: None,
        }],
    )
    .execute(&alice(), &mut stx)
    .expect("atomically reassign pending order");

    let stale_assignment = prepared_before_reassignment
        .execute(&alice(), &mut stx)
        .expect_err("completion prepared before reassignment must fail");
    assert!(matches!(
        stale_assignment,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("assignment revision")
    ));

    let mut stale_anchor = completion_instruction(order_id, replacement_provider, 46, &alice());
    stale_anchor.expected_assignment_revision = 2;
    stale_anchor.finalized_anchor.block_hash = [0xEE; 32];
    let stale_anchor = stale_anchor
        .execute(&alice(), &mut stx)
        .expect_err("completion anchored to another committed prefix must fail");
    assert!(matches!(
        stale_anchor,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("finalized anchor")
    ));

    let mut valid = completion_instruction(order_id, replacement_provider, 46, &alice());
    valid.expected_assignment_revision = 2;
    valid
        .execute(&alice(), &mut stx)
        .expect("current authority, assignment revision, and anchor must complete");

    let record = stx
        .world
        .replication_orders
        .get(&order_id)
        .expect("completed order retained");
    let completion = record
        .provider_completion(replacement_provider)
        .expect("completion audit context retained");
    assert_eq!(completion.assignment_revision, 2);
    assert_eq!(
        completion.completion_authority,
        completion_authority(&alice(), 1)
    );
    assert_eq!(completion.finalized_anchor, completion_anchor());
}

#[test]
fn completion_after_deadline_fails_without_changing_pending_order() {
    let state = make_state_with_completion_anchor();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x76; 32]);
    let providers = vec![
        ProviderId::new([0x30; 32]),
        ProviderId::new([0x31; 32]),
        ProviderId::new([0x32; 32]),
    ];
    issue_replication_order_fixture(&mut stx, order_id, &providers, &alice(), 3, 5, 15);

    let error = completion_instruction(order_id, providers[0], 16, &alice())
        .execute(&alice(), &mut stx)
        .expect_err("late completion must fail");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("exceeds deadline_epoch")
    ));
    assert_eq!(
        stx.world
            .replication_orders
            .get(&order_id)
            .expect("order remains")
            .status,
        ReplicationOrderStatus::Pending
    );
}

#[test]
fn expire_replication_order_is_deadline_bound_and_idempotent() {
    let state = make_state_with_completion_anchor();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x74; 32]);
    let providers = vec![
        ProviderId::new([0x2E; 32]),
        ProviderId::new([0x2F; 32]),
        ProviderId::new([0x30; 32]),
    ];
    issue_replication_order_fixture(&mut stx, order_id, &providers, &alice(), 3, 5, 15);

    let early = ExpireReplicationOrder {
        order_id,
        expiration_epoch: 15,
    }
    .execute(&alice(), &mut stx)
    .expect_err("deadline remains completion-eligible");
    assert!(matches!(
        early,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("must be greater than deadline_epoch")
    ));
    assert_eq!(
        stx.world
            .replication_orders
            .get(&order_id)
            .expect("order remains pending")
            .status,
        ReplicationOrderStatus::Pending
    );

    ExpireReplicationOrder {
        order_id,
        expiration_epoch: 16,
    }
    .execute(&alice(), &mut stx)
    .expect("expire after deadline");
    ExpireReplicationOrder {
        order_id,
        expiration_epoch: 16,
    }
    .execute(&alice(), &mut stx)
    .expect("exact expiration replay is idempotent");
    let conflict = ExpireReplicationOrder {
        order_id,
        expiration_epoch: 17,
    }
    .execute(&alice(), &mut stx)
    .expect_err("conflicting expiration replay must fail");
    assert!(matches!(
        conflict,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("already expired at epoch 16")
    ));
    assert_eq!(
        stx.world
            .replication_orders
            .get(&order_id)
            .expect("expired order retained")
            .status,
        ReplicationOrderStatus::Expired(16)
    );
    let completion = completion_instruction(order_id, providers[0], 15, &alice())
        .execute(&alice(), &mut stx)
        .expect_err("expired order cannot complete");
    assert!(matches!(
        completion,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("expired at epoch 16")
    ));
}

#[test]
fn expire_replication_order_rejects_completed_order_and_missing_permission() {
    let state = make_state_with_completion_anchor();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x73; 32]);
    let providers = vec![
        ProviderId::new([0x2D; 32]),
        ProviderId::new([0x2E; 32]),
        ProviderId::new([0x2F; 32]),
    ];
    issue_replication_order_fixture(&mut stx, order_id, &providers, &alice(), 3, 5, 15);

    remove_permission(&mut stx, "CanIssueSorafsReplicationOrder");
    let denied = ExpireReplicationOrder {
        order_id,
        expiration_epoch: 16,
    }
    .execute(&alice(), &mut stx)
    .expect_err("expiration requires governance issue permission");
    assert!(matches!(
        denied,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(_))
    ));
    grant_permission(&mut stx, "CanIssueSorafsReplicationOrder");
    for provider_id in providers {
        completion_instruction(order_id, provider_id, 15, &alice())
            .execute(&alice(), &mut stx)
            .expect("complete provider assignment at deadline");
    }
    let completed = ExpireReplicationOrder {
        order_id,
        expiration_epoch: 16,
    }
    .execute(&alice(), &mut stx)
    .expect_err("completed order cannot expire");
    assert!(matches!(
        completed,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("completed at epoch 15")
    ));
}

#[test]
fn retiring_manifest_expires_its_pending_replication_orders() {
    let state = make_state_with_completion_anchor();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x75; 32]);
    let providers = vec![
        ProviderId::new([0x2F; 32]),
        ProviderId::new([0x30; 32]),
        ProviderId::new([0x31; 32]),
    ];
    issue_replication_order_fixture(&mut stx, order_id, &providers, &alice(), 3, 5, 15);

    RetirePinManifest {
        digest: default_digest(),
        retired_epoch: 10,
        reason: Some("superseded".to_owned()),
    }
    .execute(&alice(), &mut stx)
    .expect("retire manifest");
    assert_eq!(
        stx.world
            .replication_orders
            .get(&order_id)
            .expect("order remains auditable")
            .status,
        ReplicationOrderStatus::Expired(10)
    );
    let error = completion_instruction(order_id, providers[0], 10, &alice())
        .execute(&alice(), &mut stx)
        .expect_err("expired order must not complete");
    assert!(matches!(
        error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("expired at epoch 10")
    ));
}

#[test]
fn complete_replication_order_requires_permission_after_manifest_setup() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x7A; 32]);
    let providers = vec![
        ProviderId::new([0x36; 32]),
        ProviderId::new([0x37; 32]),
        ProviderId::new([0x38; 32]),
    ];
    issue_replication_order_fixture(&mut stx, order_id, &providers, &alice(), 3, 30, 60);

    remove_permission(&mut stx, "CanCompleteSorafsReplicationOrder");

    let complete = completion_instruction(order_id, providers[0], 45, &alice());
    let err = complete
        .execute(&alice(), &mut stx)
        .expect_err("missing permission should reject completion");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(_))
    ));
}

#[test]
fn complete_replication_order_rejects_permissioned_non_owner_governance() {
    let mut state = make_state_with_completion_anchor();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x78; 32]);
    let providers = vec![
        ProviderId::new([0x34; 32]),
        ProviderId::new([0x44; 32]),
        ProviderId::new([0x54; 32]),
    ];
    issue_replication_order_fixture(&mut stx, order_id, &providers, &alice(), 3, 5, 15);

    let complete = completion_instruction(order_id, providers[0], 10, &alice());
    let error = complete
        .execute(&bob(), &mut stx)
        .expect_err("governance cannot impersonate the assigned provider owner");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("must be authorized by its registered owner")
    ));
    assert_eq!(
        stx.world
            .replication_orders
            .get(&order_id)
            .expect("order stored")
            .status,
        ReplicationOrderStatus::Pending
    );
}

#[test]
fn complete_replication_order_rejects_stale_authority_after_owner_transfer() {
    let mut state = make_state_with_completion_anchor();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    register_and_approve_manifest(&mut stx, default_digest(), default_chunk_digest());

    let order_id = ReplicationOrderId::new([0x79; 32]);
    let providers = vec![
        ProviderId::new([0x35; 32]),
        ProviderId::new([0x45; 32]),
        ProviderId::new([0x55; 32]),
    ];
    issue_replication_order_fixture(&mut stx, order_id, &providers, &alice(), 3, 5, 15);

    UnregisterProviderOwner::new(providers[0])
        .execute(&alice(), &mut stx)
        .expect("remove the old provider owner and completion authority");
    RegisterProviderOwner::new(providers[0], bob())
        .execute(&alice(), &mut stx)
        .expect("register the replacement provider owner");
    SetProviderIngestCompletionAuthority::new(providers[0], None, completion_authority(&bob(), 1))
        .execute(&alice(), &mut stx)
        .expect("install the replacement owner's completion authority");

    let complete = completion_instruction(order_id, providers[0], 12, &alice());
    let error = complete
        .execute(&bob(), &mut stx)
        .expect_err("owner transfer without completion-authority rotation must fail");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("must be authorized by its registered owner")
    ));
}

#[test]
fn register_capacity_declaration_inserts_record() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, record) = sample_capacity_record();
    let instruction = RegisterCapacityDeclaration {
        record: record.clone(),
    };

    instruction
        .execute(&alice(), &mut stx)
        .expect("register capacity declaration");

    let stored = stx
        .world
        .capacity_declarations
        .get(&provider)
        .expect("capacity declaration stored");
    assert_eq!(stored.committed_capacity_gib, record.committed_capacity_gib);

    let ledger = capacity_fee_entry(&stx, &provider);
    assert_eq!(
        ledger.total_declared_gib,
        u128::from(record.committed_capacity_gib)
    );
}

#[test]
fn capacity_declaration_accepts_i105_owner_literal_without_registry() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let mut declaration = sample_capacity_declaration();
    declaration.metadata = vec![CapacityMetadataEntry {
        key: PROVIDER_OWNER_METADATA_KEY.to_owned(),
        value: alice().to_string(),
    }];
    let (provider, record) = capacity_record_from_declaration(declaration);

    RegisterCapacityDeclaration { record }
        .execute(&alice(), &mut stx)
        .expect("register declaration with I105 owner");

    assert!(stx.world.capacity_declarations.get(&provider).is_some());
}

#[test]
fn record_capacity_telemetry_updates_pricing_and_credit() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = register_sample_capacity(&mut stx);

    let mut schedule = PricingScheduleRecord::launch_default();
    replace_test_tier(
        &mut schedule,
        TierRate::new(
            StorageClass::Hot,
            xor_quantity_nanos(1_000_000_000),
            xor_quantity_nanos(1_000_000),
        ),
    );
    schedule.credit = CreditPolicy {
        settlement_window_secs: SECONDS_PER_BILLING_MONTH,
        settlement_grace_secs: 0,
        low_balance_alert_bps: 2_000,
    };
    schedule.collateral = CollateralPolicy {
        multiplier_bps: 30_000,
        onboarding_discount_bps: 5_000,
        onboarding_period_secs: SECONDS_PER_BILLING_MONTH,
    };
    install_pricing_schedule(&mut stx, schedule);

    let credit = ProviderCreditRecord::new(
        provider,
        xor_quantity_nanos(15_000_000_000),
        Quantity::zero(),
        Quantity::zero(),
        Quantity::zero(),
        0,
        0,
        Metadata::default(),
    );
    install_provider_credit(&mut stx, credit);

    let telemetry = CapacityTelemetryRecord::new(
        provider,
        0,
        SECONDS_PER_BILLING_MONTH,
        75,
        75,
        10,
        1,
        1,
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
    assert_eq!(ledger.storage_fee, xor_quantity_nanos(10_000_000_000));
    assert_eq!(ledger.egress_fee, Quantity::zero());
    assert_eq!(ledger.accrued_fee, xor_quantity_nanos(10_000_000_000));
    assert_eq!(
        ledger.expected_settlement,
        xor_quantity_nanos(10_000_000_000)
    );

    let credit_after = provider_credit_entry(&stx, &provider);
    assert_eq!(
        credit_after.available_credit,
        xor_quantity_nanos(5_000_000_000)
    );
    assert_eq!(
        credit_after.expected_settlement,
        xor_quantity_nanos(10_000_000_000)
    );
    assert_eq!(
        credit_after.required_bond,
        xor_quantity_nanos(30_000_000_000)
    );
    assert_eq!(credit_after.low_balance_since_epoch, None);
}

#[test]
fn record_capacity_telemetry_caps_credit_debit_at_zero() {
    // The zero lower bound is enforced fail-closed: an unaffordable debit
    // is rejected atomically rather than clamped into a partial charge.
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = register_sample_capacity(&mut stx);

    let mut schedule = PricingScheduleRecord::launch_default();
    replace_test_tier(
        &mut schedule,
        TierRate::new(
            StorageClass::Hot,
            xor_quantity_nanos(1_000_000_000),
            xor_quantity_nanos(1),
        ),
    );
    schedule.credit.settlement_window_secs = SECONDS_PER_BILLING_MONTH;
    install_pricing_schedule(&mut stx, schedule);

    UpsertProviderCredit {
        record: provider_credit_nanos(provider, 1, 0),
    }
    .execute(&alice(), &mut stx)
    .expect("seed one-nano provider credit");
    let ledger_before = stx
        .world
        .capacity_fee_ledger
        .get(&provider)
        .cloned()
        .expect("capacity ledger exists");

    let telemetry = CapacityTelemetryRecord::new(
        provider,
        0,
        SECONDS_PER_BILLING_MONTH,
        75,
        75,
        1,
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
    let err = RecordCapacityTelemetry { record: telemetry }
        .execute(&alice(), &mut stx)
        .expect_err("debit larger than credit must fail closed");
    assert!(
        matches!(
            err,
            InstructionExecutionError::InvariantViolation(ref message)
                if message.contains("credit debit")
                    && message.contains("exceeds available balance")
        ),
        "unexpected insufficient-credit error: {err:?}"
    );

    let credit = provider_credit_entry(&stx, &provider);
    assert_eq!(credit.available_credit, xor_quantity_nanos(1));
    assert_eq!(
        stx.world.capacity_fee_ledger.get(&provider),
        Some(&ledger_before),
        "failed debit must leave the existing capacity ledger unchanged"
    );
}

#[test]
fn record_capacity_telemetry_rejects_quantity_overflow_without_partial_mutation() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = register_sample_capacity(&mut stx);

    let mut schedule = PricingScheduleRecord::launch_default();
    replace_test_tier(
        &mut schedule,
        TierRate::new(
            StorageClass::Hot,
            max_positive_quantity(),
            xor_quantity_nanos(1),
        ),
    );
    schedule.credit.settlement_window_secs = SECONDS_PER_BILLING_MONTH;
    SetPricingSchedule { schedule }
        .execute(&alice(), &mut stx)
        .expect("maximum bounded price is structurally valid");

    UpsertProviderCredit {
        record: provider_credit_nanos(provider, 10_000_000_000, 0),
    }
    .execute(&alice(), &mut stx)
    .expect("seed provider credit");
    let ledger_before = stx
        .world
        .capacity_fee_ledger
        .get(&provider)
        .cloned()
        .expect("capacity ledger exists");
    let credit_before = stx
        .world
        .provider_credit_ledger
        .get(&provider)
        .cloned()
        .expect("provider credit exists");

    let telemetry = CapacityTelemetryRecord::new(
        provider,
        0,
        SECONDS_PER_BILLING_MONTH,
        75,
        75,
        10,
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
    let error = RecordCapacityTelemetry { record: telemetry }
        .execute(&alice(), &mut stx)
        .expect_err("overflowing storage charge must be rejected");
    assert!(matches!(
        error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("SoraFS storage fee calculation failed")
    ));
    assert_eq!(
        stx.world.capacity_fee_ledger.get(&provider),
        Some(&ledger_before),
        "rejected arithmetic must not mutate capacity accounting"
    );
    assert_eq!(
        stx.world.provider_credit_ledger.get(&provider),
        Some(&credit_before),
        "rejected arithmetic must not mutate provider credit"
    );
}

#[test]
fn record_capacity_telemetry_rejects_overcommit_and_zero_capacity() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = register_sample_capacity(&mut stx);

    let oversized = CapacityTelemetryRecord::new(
        provider, 0, 10, 2_048, 2_048, 2_048, 1, 1, 10_000, 10_000, 1, 0, 0, 0, 0,
    )
    .with_nonce(10);
    let err = RecordCapacityTelemetry { record: oversized }
        .execute(&alice(), &mut stx)
        .expect_err("telemetry exceeding committed capacity must be rejected");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message
        )) if message.contains("capacity_exceeds_commitment")
    ));

    let zero_capacity = CapacityTelemetryRecord::new(
        provider, 10, 20, 10, 10, 0, 1, 1, 10_000, 10_000, 1, 0, 0, 0, 0,
    )
    .with_nonce(20);
    let err = RecordCapacityTelemetry {
        record: zero_capacity,
    }
    .execute(&alice(), &mut stx)
    .expect_err("telemetry with zero capacity must be rejected");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message
        )) if message.contains("zero_capacity_window")
    ));
}

#[test]
fn record_capacity_telemetry_rejects_overlap_gap_and_replay() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = register_sample_capacity(&mut stx);

    record_capacity_window(&mut stx, provider, 0, 10, 50, 50, 25, 9_500, 9_500, 0);

    let overlap = CapacityTelemetryRecord::new(
        provider, 5, 12, 50, 50, 25, 1, 1, 9_500, 9_500, 0, 0, 0, 0, 0,
    )
    .with_nonce(12);
    let err = RecordCapacityTelemetry { record: overlap }
        .execute(&alice(), &mut stx)
        .expect_err("overlapping telemetry must be rejected");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message
        )) if message.contains("overlapping_window")
    ));

    let replay = CapacityTelemetryRecord::new(
        provider, 11, 18, 50, 50, 25, 1, 1, 9_500, 9_500, 0, 0, 0, 0, 0,
    )
    .with_nonce(10);
    let err = RecordCapacityTelemetry { record: replay }
        .execute(&alice(), &mut stx)
        .expect_err("replayed nonce must be rejected");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message
        )) if message.contains("replayed_nonce")
    ));

    stx.gov.sorafs_telemetry.max_window_gap = core::time::Duration::from_secs(2);
    let gap = CapacityTelemetryRecord::new(
        provider, 30, 35, 50, 50, 25, 1, 1, 9_500, 9_500, 0, 0, 0, 0, 0,
    )
    .with_nonce(35);
    let err = RecordCapacityTelemetry { record: gap }
        .execute(&alice(), &mut stx)
        .expect_err("gap beyond policy must be rejected");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message
        )) if message.contains("window_gap_exceeded")
    ));
}

#[test]
fn record_capacity_telemetry_rejects_replay_when_nonce_optional() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = register_sample_capacity(&mut stx);

    stx.gov.sorafs_telemetry.require_nonce = false;
    record_capacity_window(&mut stx, provider, 0, 10, 50, 50, 25, 9_500, 9_500, 0);

    let replay = CapacityTelemetryRecord::new(
        provider, 11, 18, 50, 50, 25, 1, 1, 9_500, 9_500, 0, 0, 0, 0, 0,
    )
    .with_nonce(10);
    let err = RecordCapacityTelemetry { record: replay }
        .execute(&alice(), &mut stx)
        .expect_err("replayed nonce must be rejected even when optional");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message
        )) if message.contains("replayed_nonce")
    ));
}

#[test]
fn record_capacity_telemetry_requires_authorised_submitter() {
    let mut state = make_state();
    let bob = bob();
    seed_sorafs_permissions(&mut state, &bob);
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = register_sample_capacity(&mut stx);

    stx.gov.sorafs_telemetry.submitters = vec![alice()];
    stx.gov.sorafs_telemetry.require_submitter = true;
    let telemetry = CapacityTelemetryRecord::new(
        provider, 0, 10, 50, 50, 25, 1, 1, 10_000, 10_000, 0, 0, 0, 0, 0,
    )
    .with_nonce(10);
    let err = RecordCapacityTelemetry { record: telemetry }
        .execute(&bob, &mut stx)
        .expect_err("unauthorised submitter must be rejected");
    let message = smart_contract_error_message(&err);
    assert!(
        message.contains("unauthorised_submitter"),
        "unexpected error message: {message}"
    );
}

#[test]
fn record_capacity_telemetry_provider_override_allows_owner_when_global_rejects() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let (provider, declaration) = capacity_record_with_owner(&bob());
    RegisterCapacityDeclaration {
        record: declaration,
    }
    .execute(&bob(), &mut stx)
    .expect("register capacity declaration");

    stx.gov.sorafs_telemetry.require_submitter = true;
    stx.gov.sorafs_telemetry.submitters = vec![alice()];
    stx.gov
        .sorafs_telemetry
        .per_provider_submitters
        .insert(provider, vec![bob()]);

    let telemetry = CapacityTelemetryRecord::new(
        provider, 0, 10, 50, 50, 25, 1, 1, 10_000, 10_000, 0, 0, 0, 0, 0,
    )
    .with_nonce(10);
    RecordCapacityTelemetry { record: telemetry }
        .execute(&bob(), &mut stx)
        .expect("per-provider allow-list should allow owner");
}

#[test]
fn record_capacity_telemetry_provider_override_blocks_owner_not_listed() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = register_sample_capacity(&mut stx);

    stx.gov.sorafs_telemetry.require_submitter = true;
    stx.gov.sorafs_telemetry.submitters = vec![alice()];
    stx.gov
        .sorafs_telemetry
        .per_provider_submitters
        .insert(provider, vec![bob()]);

    let telemetry = CapacityTelemetryRecord::new(
        provider, 0, 10, 50, 50, 25, 1, 1, 10_000, 10_000, 0, 0, 0, 0, 0,
    )
    .with_nonce(10);
    let err = RecordCapacityTelemetry { record: telemetry }
        .execute(&alice(), &mut stx)
        .expect_err("owner not in provider allow-list must be rejected");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message
        )) if message.contains("unauthorised_submitter_provider")
    ));
}

#[test]
#[allow(clippy::too_many_lines)]
fn record_capacity_telemetry_penalises_persistent_under_delivery() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    stx.gov.sorafs_penalty = iroha_config::parameters::actual::SorafsPenaltyPolicy {
        utilisation_floor_bps: 9_500,
        uptime_floor_bps: 9_500,
        por_success_floor_bps: 9_500,
        strike_threshold: 2,
        penalty_bond_bps: 5_000,
        cooldown_windows: 2,
        max_pdp_failures: 0,
        max_potr_breaches: 0,
    };

    let provider = register_sample_capacity(&mut stx);

    let mut schedule = PricingScheduleRecord::launch_default();
    schedule.credit = CreditPolicy {
        settlement_window_secs: SECONDS_PER_BILLING_MONTH,
        settlement_grace_secs: 0,
        low_balance_alert_bps: 2_000,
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

    let credit = ProviderCreditRecord::new(
        provider,
        xor_quantity_nanos(1_000_000_000_000),
        xor_quantity_nanos(8_000_000_000),
        Quantity::zero(),
        Quantity::zero(),
        0,
        0,
        Metadata::default(),
    );
    install_provider_credit(&mut stx, credit);

    let window = SECONDS_PER_BILLING_MONTH;

    record_capacity_window(
        &mut stx, provider, 0, window, 100, 90, 40, 7_500, 7_400, 128,
    );
    let credit_snapshot = provider_credit_entry(&stx, &provider);
    assert_eq!(credit_snapshot.under_delivery_strikes, 1);
    assert_eq!(credit_snapshot.slashed, Quantity::zero());
    assert_eq!(credit_snapshot.last_penalty_epoch, None);
    let ledger_snapshot = capacity_fee_entry(&stx, &provider);
    assert_eq!(ledger_snapshot.penalty_events, 0);
    assert_eq!(ledger_snapshot.penalty_slashed, Quantity::zero());

    record_capacity_window(
        &mut stx,
        provider,
        window,
        window * 2,
        100,
        90,
        40,
        7_500,
        7_400,
        128,
    );
    let credit_snapshot = provider_credit_entry(&stx, &provider);
    let first_penalty = credit_snapshot.slashed.clone();
    assert!(!first_penalty.is_zero(), "penalty must slash collateral");
    assert_eq!(credit_snapshot.under_delivery_strikes, 0);
    assert_eq!(credit_snapshot.last_penalty_epoch, Some(window * 2));
    assert_eq!(credit_snapshot.bonded, xor_quantity_nanos(4_000_000_000));
    let ledger_snapshot = capacity_fee_entry(&stx, &provider);
    assert_eq!(ledger_snapshot.penalty_events, 1);
    assert_eq!(ledger_snapshot.penalty_slashed, first_penalty);

    record_capacity_window(
        &mut stx,
        provider,
        window * 2,
        window * 3,
        100,
        90,
        40,
        7_500,
        7_400,
        128,
    );
    let credit_snapshot = provider_credit_entry(&stx, &provider);
    assert_eq!(credit_snapshot.slashed, first_penalty);
    assert_eq!(credit_snapshot.under_delivery_strikes, 1);
    assert_eq!(credit_snapshot.last_penalty_epoch, Some(window * 2));
    let ledger_snapshot = capacity_fee_entry(&stx, &provider);
    assert_eq!(ledger_snapshot.penalty_events, 1);
    assert_eq!(ledger_snapshot.penalty_slashed, first_penalty);

    record_capacity_window(
        &mut stx,
        provider,
        window * 3,
        window * 4,
        100,
        90,
        40,
        7_500,
        7_400,
        128,
    );
    let credit_snapshot = provider_credit_entry(&stx, &provider);
    assert_eq!(credit_snapshot.bonded, xor_quantity_nanos(2_000_000_000));
    assert_eq!(credit_snapshot.under_delivery_strikes, 0);
    assert_eq!(credit_snapshot.last_penalty_epoch, Some(window * 4));
    let total_slashed = credit_snapshot.slashed.clone();
    assert!(
        total_slashed > first_penalty,
        "penalty total should increase after second slash"
    );
    assert_eq!(total_slashed, xor_quantity_nanos(6_000_000_000));
    let ledger_snapshot = capacity_fee_entry(&stx, &provider);
    assert_eq!(ledger_snapshot.penalty_events, 2);
    assert_eq!(ledger_snapshot.penalty_slashed, total_slashed);
}

#[test]
#[allow(clippy::too_many_lines)]
fn record_capacity_telemetry_respects_cooldown_between_penalties() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    stx.gov.sorafs_penalty = iroha_config::parameters::actual::SorafsPenaltyPolicy {
        utilisation_floor_bps: 9_500,
        uptime_floor_bps: 9_500,
        por_success_floor_bps: 9_500,
        strike_threshold: 1,
        penalty_bond_bps: 5_000,
        cooldown_windows: 2,
        max_pdp_failures: u32::MAX,
        max_potr_breaches: u32::MAX,
    };

    let provider = register_sample_capacity(&mut stx);

    let mut schedule = PricingScheduleRecord::launch_default();
    schedule.credit = CreditPolicy {
        settlement_window_secs: 10,
        settlement_grace_secs: 0,
        low_balance_alert_bps: 1_000,
    };
    let settlement_window_secs = schedule.credit.settlement_window_secs;
    install_pricing_schedule(&mut stx, schedule);

    let bonded = xor_quantity_nanos(8_000_000_000);
    let credit = ProviderCreditRecord::new(
        provider,
        xor_quantity_nanos(10_000_000_000),
        bonded.clone(),
        Quantity::zero(),
        Quantity::zero(),
        0,
        0,
        Metadata::default(),
    );
    install_provider_credit(&mut stx, credit);

    let penalty_policy = stx.gov.sorafs_penalty;
    let cooldown_secs = penalty_policy.cooldown_window_secs(settlement_window_secs);
    let expected_first_penalty =
        round_xor_quantity_ratio(&bonded, u128::from(penalty_policy.penalty_bond_bps), 10_000)
            .expect("expected first penalty");

    record_capacity_window(
        &mut stx,
        provider,
        0,
        settlement_window_secs,
        100,
        90,
        40,
        7_500,
        7_400,
        0,
    );
    let credit_snapshot = provider_credit_entry(&stx, &provider);
    let ledger_snapshot = capacity_fee_entry(&stx, &provider);
    assert_eq!(ledger_snapshot.penalty_events, 1);
    assert_eq!(ledger_snapshot.penalty_slashed, expected_first_penalty);
    assert_eq!(credit_snapshot.slashed, expected_first_penalty);
    assert_eq!(
        credit_snapshot.last_penalty_epoch,
        Some(settlement_window_secs)
    );
    let bonded_after_first = bonded
        .checked_sub(&expected_first_penalty)
        .expect("bond covers first penalty");

    record_capacity_window(
        &mut stx,
        provider,
        settlement_window_secs,
        settlement_window_secs * 2,
        100,
        90,
        40,
        7_500,
        7_400,
        0,
    );
    let credit_snapshot = provider_credit_entry(&stx, &provider);
    let ledger_snapshot = capacity_fee_entry(&stx, &provider);
    assert_eq!(ledger_snapshot.penalty_events, 1);
    assert_eq!(ledger_snapshot.penalty_slashed, expected_first_penalty);
    assert_eq!(credit_snapshot.slashed, expected_first_penalty);
    assert_eq!(
        credit_snapshot.last_penalty_epoch,
        Some(settlement_window_secs)
    );
    assert_eq!(credit_snapshot.under_delivery_strikes, 1);

    record_capacity_window(
        &mut stx,
        provider,
        settlement_window_secs * 2,
        settlement_window_secs * 3,
        100,
        90,
        40,
        7_500,
        7_400,
        0,
    );
    let credit_snapshot = provider_credit_entry(&stx, &provider);
    let ledger_snapshot = capacity_fee_entry(&stx, &provider);
    let expected_second_penalty = round_xor_quantity_ratio(
        &bonded_after_first,
        u128::from(penalty_policy.penalty_bond_bps),
        10_000,
    )
    .expect("expected second penalty");
    let expected_total_penalty = expected_first_penalty
        .checked_add(&expected_second_penalty)
        .expect("expected cumulative penalty");
    assert!(
        settlement_window_secs
            .checked_add(cooldown_secs)
            .expect("settlement plus cooldown")
            <= settlement_window_secs * 3,
        "third window must fall outside cooldown"
    );
    assert_eq!(ledger_snapshot.penalty_events, 2);
    assert_eq!(ledger_snapshot.penalty_slashed, expected_total_penalty);
    assert_eq!(credit_snapshot.slashed, expected_total_penalty);
    assert_eq!(
        credit_snapshot.last_penalty_epoch,
        Some(settlement_window_secs * 3)
    );
    assert_eq!(
        credit_snapshot.bonded,
        bonded
            .checked_sub(&expected_total_penalty)
            .expect("bond covers cumulative penalty")
    );
    assert_eq!(credit_snapshot.under_delivery_strikes, 0);
}

#[derive(Clone, Copy)]
enum PdpFailureCase {
    WithChallenges,
    WithoutChallengeCount,
}

fn assert_pdp_failure_forces_penalty(case: PdpFailureCase) {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = seed_proof_penalty_fixture(
        &mut stx,
        proof_penalty_policy(3, 5_000, 1, 0, 0),
        6_000_000_000,
    );

    let window = SECONDS_PER_BILLING_MONTH;
    record_capacity_window_with_proofs(
        &mut stx,
        provider,
        0,
        window,
        100,
        100,
        80,
        10_000,
        10_000,
        0,
        ProofWindowCounters {
            pdp_challenges: match case {
                PdpFailureCase::WithChallenges => 5,
                PdpFailureCase::WithoutChallengeCount => 0,
            },
            pdp_failures: 1,
            ..ProofWindowCounters::default()
        },
    );

    let credit_snapshot = provider_credit_entry(&stx, &provider);
    assert!(
        !credit_snapshot.slashed.is_zero(),
        "PDP failure should slash collateral immediately, even without a challenge count"
    );
    if matches!(case, PdpFailureCase::WithChallenges) {
        assert_eq!(credit_snapshot.under_delivery_strikes, 0);
    }
    assert_eq!(credit_snapshot.last_penalty_epoch, Some(window));

    let ledger_snapshot = capacity_fee_entry(&stx, &provider);
    assert_eq!(ledger_snapshot.penalty_events, 1);
    assert_eq!(ledger_snapshot.penalty_slashed, credit_snapshot.slashed);
}

#[test]
fn record_capacity_telemetry_forces_penalty_on_pdp_failure() {
    assert_pdp_failure_forces_penalty(PdpFailureCase::WithChallenges);
}

#[test]
fn record_capacity_telemetry_penalises_pdp_failures_without_challenge_count() {
    assert_pdp_failure_forces_penalty(PdpFailureCase::WithoutChallengeCount);
}

#[test]
fn record_capacity_telemetry_does_not_mutate_capacity_disputes() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = seed_proof_penalty_fixture(
        &mut stx,
        proof_penalty_policy(3, 5_000, 1, 0, 0),
        6_000_000_000,
    );

    let window = SECONDS_PER_BILLING_MONTH;
    let proof = ProofWindowCounters {
        pdp_challenges: 5,
        pdp_failures: 2,
        potr_windows: 0,
        potr_breaches: 0,
    };
    record_capacity_window_with_proofs(
        &mut stx, provider, 0, window, 100, 90, 40, 7_500, 7_400, 128, proof,
    );

    assert_eq!(
        stx.world.capacity_disputes.iter().count(),
        0,
        "telemetry must not bypass canonical RegisterCapacityDispute execution"
    );
}

#[test]
fn duplicate_proof_failure_telemetry_remains_dispute_free() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = seed_proof_penalty_fixture(
        &mut stx,
        proof_penalty_policy(3, 5_000, 1, 0, 0),
        6_000_000_000,
    );

    let window = SECONDS_PER_BILLING_MONTH;
    let telemetry = CapacityTelemetryRecord::new(
        provider, 0, window, 100, 90, 40, 1, 1, 7_500, 7_400, 128, 5, 1, 0, 0,
    )
    .with_nonce(window);
    RecordCapacityTelemetry { record: telemetry }
        .execute(&alice(), &mut stx)
        .expect("first telemetry submission");
    RecordCapacityTelemetry { record: telemetry }
        .execute(&alice(), &mut stx)
        .expect("duplicate telemetry submission");

    assert_eq!(
        stx.world.capacity_disputes.iter().count(),
        0,
        "duplicate telemetry must not create an independent capacity dispute"
    );
}

#[test]
fn proof_failure_telemetry_replay_is_deterministic() {
    fn run_once() -> (CapacityFeeLedgerEntry, ProviderCreditRecord) {
        let state = make_state();
        let mut block = state.block(block_header());
        let mut stx = block.sorafs_test_transaction();

        let provider = seed_proof_penalty_fixture(
            &mut stx,
            proof_penalty_policy(3, 5_000, 1, 0, 0),
            6_000_000_000,
        );

        let window = SECONDS_PER_BILLING_MONTH;
        record_capacity_window_with_proofs(
            &mut stx,
            provider,
            0,
            window,
            96,
            96,
            70,
            9_800,
            9_600,
            256,
            ProofWindowCounters {
                pdp_challenges: 4,
                pdp_failures: 2,
                potr_windows: 2,
                potr_breaches: 1,
            },
        );

        let ledger = capacity_fee_entry(&stx, &provider).clone();
        let credit_snapshot = provider_credit_entry(&stx, &provider).clone();
        assert_eq!(
            stx.world.capacity_disputes.iter().count(),
            0,
            "telemetry replay must stay outside canonical dispute mutation"
        );
        (ledger, credit_snapshot)
    }

    let (ledger_a, credit_a) = run_once();
    let (ledger_b, credit_b) = run_once();

    assert_eq!(ledger_a, ledger_b, "ledger replay must be deterministic");
    assert_eq!(credit_a, credit_b, "credits must replay identically");
}

#[test]
fn record_capacity_telemetry_emits_proof_health_event() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = seed_proof_penalty_fixture(
        &mut stx,
        proof_penalty_policy(2, 5_000, 0, 0, 0),
        5_000_000_000,
    );

    let window = SECONDS_PER_BILLING_MONTH;
    record_capacity_window_with_proofs(
        &mut stx,
        provider,
        0,
        window,
        64,
        64,
        40,
        10_000,
        10_000,
        0,
        ProofWindowCounters {
            pdp_challenges: 4,
            pdp_failures: 2,
            ..ProofWindowCounters::default()
        },
    );

    let event = stx
        .proof_health_alert()
        .expect("proof health alert should be emitted");

    assert_eq!(event.provider_id, provider);
    assert_eq!(event.window_end_epoch, window);
    assert!(event.triggered_by_pdp);
    assert!(!event.triggered_by_potr);
    assert_eq!(event.pdp_failures, 2);
    assert_eq!(event.max_pdp_failures, 0);
    assert!(!event.cooldown_active);
    assert_eq!(event.prior_strikes, 0);
    let credit_snapshot = provider_credit_entry(&stx, &provider);
    assert_eq!(event.penalty_applied, credit_snapshot.slashed);
}

#[test]
#[allow(clippy::too_many_lines)]
fn proof_health_alert_emitted_for_potr_failures() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = seed_proof_penalty_fixture(
        &mut stx,
        proof_penalty_policy(1, 4_000, 0, u32::MAX, 0),
        3_500_000_000,
    );

    let window = SECONDS_PER_BILLING_MONTH;
    record_capacity_window_with_proofs(
        &mut stx,
        provider,
        0,
        window,
        64,
        64,
        50,
        10_000,
        10_000,
        0,
        ProofWindowCounters {
            potr_windows: 3,
            potr_breaches: 1,
            ..ProofWindowCounters::default()
        },
    );

    let event = stx
        .proof_health_alert()
        .expect("proof health alert should be emitted");

    assert_eq!(event.provider_id, provider);
    assert!(event.triggered_by_potr);
    assert!(!event.triggered_by_pdp);
    assert_eq!(event.potr_breaches, 1);
    assert_eq!(event.max_potr_breaches, 0);
    assert_eq!(event.prior_strikes, 0);
    assert!(!event.cooldown_active);
    let credit_snapshot = provider_credit_entry(&stx, &provider);
    assert_eq!(event.penalty_applied, credit_snapshot.slashed);
}

#[test]
#[allow(clippy::too_many_lines)]
fn proof_health_alert_reports_cooldown_state() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();

    let provider = seed_proof_penalty_fixture(
        &mut stx,
        proof_penalty_policy(1, 5_000, 2, 0, u32::MAX),
        4_000_000_000,
    );

    let window = SECONDS_PER_BILLING_MONTH;
    record_capacity_window_with_proofs(
        &mut stx,
        provider,
        0,
        window,
        64,
        64,
        40,
        10_000,
        10_000,
        0,
        ProofWindowCounters {
            pdp_challenges: 2,
            pdp_failures: 1,
            ..ProofWindowCounters::default()
        },
    );
    record_capacity_window_with_proofs(
        &mut stx,
        provider,
        window,
        window * 2,
        64,
        64,
        38,
        10_000,
        10_000,
        0,
        ProofWindowCounters {
            pdp_challenges: 1,
            pdp_failures: 1,
            ..ProofWindowCounters::default()
        },
    );

    let alerts: Vec<_> = stx
        .world
        .internal_event_buf
        .iter()
        .filter_map(|entry| match entry.as_ref() {
            DataEvent::Sorafs(SorafsGatewayEvent::ProofHealth(alert)) => Some(alert.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(alerts.len(), 2);
    let first = &alerts[0];
    let second = &alerts[1];
    assert!(!first.cooldown_active);
    assert!(second.cooldown_active);
    assert!(!first.penalty_applied.is_zero());
    assert_eq!(second.penalty_applied, Quantity::zero());
    assert!(first.window_end_epoch < second.window_end_epoch);
    let credit_snapshot = provider_credit_entry(&stx, &provider);
    assert_eq!(credit_snapshot.slashed, first.penalty_applied);
}
