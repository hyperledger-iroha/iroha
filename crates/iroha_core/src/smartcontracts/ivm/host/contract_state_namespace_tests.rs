#[test]
fn state_syscall_works_without_access_logging() {
    let authority: AccountId = fixture_account("alice");
    let mut host = local_contract_host(authority);
    let mut vm = IVM::new(10_000);
    let path: StatePath = "counter".parse().unwrap();
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let value_bytes = norito::to_bytes(&1_u64).expect("encode state value");
    let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &value_bytes);
    vm.set_register(10, path_ptr);
    vm.set_register(11, value_ptr);
    assert_eq!(
        (host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm))
            .expect("expected successful VM operation"),
        test_state_value_gas(&path, value_bytes.len()),
        "STATE_SET should succeed without access logging"
    );
    vm.set_register(10, path_ptr);
    assert_eq!(
        (host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm))
            .expect("expected successful VM operation"),
        test_state_value_gas(&path, value_bytes.len()),
        "STATE_GET should succeed without access logging"
    );
    let out_ptr = vm.register(10);
    let tlv = vm.memory.validate_tlv(out_ptr).expect("state get tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let value: u64 = norito::decode_from_bytes(tlv.payload).expect("decode state value");
    assert_eq!(value, 1);
}
#[test]
fn state_set_budget_exhaustion_traps_without_staging_a_write() {
    let authority: AccountId = fixture_account("alice");
    let mut host = local_contract_host(authority);
    host.restrict_output_limits(HostOutputLimits::new(0, u64::MAX));
    let mut vm = IVM::new(10_000);
    let path: StatePath = "counter".parse().expect("valid state path");
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let value_bytes = norito::to_bytes(&1_u64).expect("encode state value");
    let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &value_bytes);
    vm.set_register(10, path_ptr);
    vm.set_register(11, value_ptr);
    assert!(
        matches!((&(host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm)), &(ivm::VMError::Trap(VmTrap::HostOutputBudgetExceeded {
            resource: ivm::HostOutputResource::Items,
            attempted: 1,
            limit: 0,
        }))), (Err(ivm::VMError::Trap(VmTrap::HostOutputBudgetExceeded{resource:__actual_0, attempted:__actual_1, limit:__actual_2})), ivm::VMError::Trap(VmTrap::HostOutputBudgetExceeded{resource:__expected_0, attempted:__expected_1, limit:__expected_2})) if __actual_0 == __expected_0 && __actual_1 == __expected_1 && __actual_2 == __expected_2)
    );
    assert!(
        host.durable_state_overlay.is_empty(),
        "a rejected durable write must not be staged"
    );
}

// Existing namespace and generic/debug state boundary tests, included in host::tests.
#[test]
fn reserve_namespace_syscalls_preserve_reads_but_refuse_raw_mutations() {
    let authority = fixture_account("alice");
    for text in [
        "sorafs_reserve_state_v1",
        "sorafs_reserve_provider_v1_00",
        "sorafs_reserve_movement_v1_00",
        "sorafs_reserve_appeal_v1_00",
        "sorafs_reserve_event_v1_0001",
        "sorafs_reserve_unknown_record",
    ] {
        let path: StatePath = text.parse().unwrap();
        let original = norito::to_bytes(&7_u64).unwrap();
        // Local-debug execution reaches the lower-level namespace admission. Ordinary generic
        // execution separately forbids all durable syscalls; this test grants no on-chain scope.
        let mut host = local_contract_host(authority.clone());
        host.set_durable_state_snapshot(BTreeMap::from([(path.clone(), original.clone())]));
        let mut vm = IVM::new(10_000);
        let path_ptr = store_state_path_tlv(&mut vm, &path);
        let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &original);
        for syscall in [ivm_sys::SYSCALL_STATE_SET, ivm_sys::SYSCALL_STATE_DEL] {
            vm.set_register(10, path_ptr);
            vm.set_register(11, value_ptr);
            assert!(
                matches!(
                    (
                        &(host.syscall(syscall, &mut vm)),
                        &(ivm::VMError::Trap(VmTrap::PermissionDenied))
                    ),
                    (
                        Err(ivm::VMError::Trap(VmTrap::PermissionDenied)),
                        ivm::VMError::Trap(VmTrap::PermissionDenied)
                    )
                ),
                "{text} syscall {syscall}"
            );
            assert!(host.durable_state_overlay.is_empty());
        }
        vm.set_register(10, path_ptr);
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm)
            .expect("existing reserve read policy is unchanged");
        let value = vm.memory.validate_tlv(vm.register(10)).unwrap();
        assert_eq!(value.payload, original.as_slice());
    }
}

#[test]
fn reserve_namespace_syscalls_allow_adjacent_user_keys() {
    for text in [
        "sorafs_reserve",
        "sorafs_reserve/user",
        "sorafs_reservex_state_v1",
    ] {
        let path: StatePath = text.parse().unwrap();
        let mut host = local_contract_host(fixture_account("alice"));
        let mut vm = IVM::new(10_000);
        let path_ptr = store_state_path_tlv(&mut vm, &path);
        let original = norito::to_bytes(&7_u64).unwrap();
        let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &original);
        vm.set_register(10, path_ptr);
        vm.set_register(11, value_ptr);
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm)
            .expect("adjacent ordinary key remains writable");
        assert_eq!(host.durable_state_overlay.get(&path), Some(&Some(original)));
        vm.set_register(10, path_ptr);
        host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm)
            .expect("adjacent ordinary key remains deletable");
        assert_eq!(host.durable_state_overlay.get(&path), Some(&None));
    }
}

#[test]
fn reserve_namespace_retained_host_artifacts_refuse_before_any_effect() {
    let authority = fixture_account("alice");
    let state = contract_test_state(&authority);
    let mut block = state.block(BlockHeader::new(
        (u64::try_from(state.view().height()).unwrap() + 1)
            .try_into()
            .unwrap(),
        state.view().latest_block_hash(),
        None,
        0,
        0,
    ));
    for text in ["sorafs_reserve_state_v1", "sorafs_reserve_event_v1_0001"] {
        for replacement in [Some(vec![8]), None] {
            let path: StatePath = text.parse().unwrap();
            let ordinary: StatePath = "ordinary_before_reserve".parse().unwrap();
            let metadata: Name = "reserve_artifact_must_not_apply".parse().unwrap();
            let original = vec![7];
            let mut tx = block.transaction();
            tx.world
                .smart_contract_state
                .insert(path.clone(), original.clone());
            bind_artifact_test_signed_root(&mut tx, &authority);
            // Deliberately model a retained artifact that bypassed syscall admission. This is
            // data supplied to the production application owner, not native reserve authority.
            let writes = BTreeMap::from([
                (ordinary.clone(), Some(vec![1])),
                (path.clone(), replacement),
            ]);
            let artifacts = HostExecutionArtifacts {
                carrier_queue_backing: None,
                x509_queue_backing: None,
                queued: vec![QueuedEffect {
                    payload: crate::smartcontracts::ivm::host::QueuedEffectPayload::Instruction(
                        SetKeyValue::account(authority.clone(), metadata.clone(), Json::new(true))
                            .into(),
                    ),
                    authority: authority.clone(),
                    contract_runtime_context: None,
                    entrypoint_authorization: None,
                }],
                entrypoint_authorization: None,
                confidential_gas_delta: 7,
                completed_axt: Vec::new(),
                durable_state_authorizations: writes
                    .keys()
                    .cloned()
                    .map(|key| (key, None))
                    .collect(),
                durable_state_overlay: writes,
            };
            let error = artifacts
                .apply_to_transaction(&mut tx, &authority)
                .unwrap_err();
            assert!(
                matches!(error, ValidationFail::NotPermitted(reason) if reason.contains("native reserve state"))
            );
            assert_eq!(tx.world.smart_contract_state.get(&path), Some(&original));
            assert!(tx.world.smart_contract_state.get(&ordinary).is_none());
            assert!(
                tx.world
                    .account(&authority)
                    .unwrap()
                    .metadata()
                    .get(&metadata)
                    .is_none()
            );
            assert_eq!(tx.confidential_gas_used_in_tx, 0);
            tx.finish_execution_effect_budget().unwrap();
        }
    }
    for replacement in [Some(vec![8]), None] {
        let path: StatePath = "sorafs_reservex_state_v1".parse().unwrap();
        let mut tx = block.transaction();
        tx.world.smart_contract_state.insert(path.clone(), vec![7]);
        bind_artifact_test_signed_root(&mut tx, &authority);
        let artifacts = HostExecutionArtifacts {
            carrier_queue_backing: None,
            x509_queue_backing: None,
            queued: Vec::new(),
            entrypoint_authorization: None,
            confidential_gas_delta: 0,
            completed_axt: Vec::new(),
            durable_state_authorizations: BTreeMap::from([(path.clone(), None)]),
            durable_state_overlay: BTreeMap::from([(path.clone(), replacement.clone())]),
        };
        artifacts
            .apply_to_transaction(&mut tx, &authority)
            .expect("adjacent ordinary artifacts still apply");
        assert_eq!(
            tx.world.smart_contract_state.get(&path),
            replacement.as_ref()
        );
        tx.finish_execution_effect_budget().unwrap();
    }
}

#[test]
fn contract_state_namespace_access_covers_consensus_owned_prefixes() {
    for key in [
        "retail_day_policy_v1",
        "retail_day_policy_v1/deadbeef/7",
        "retail_day_activation_v1/deadbeef",
        "retail_day_identity_v1/deadbeef/7/cafebabe",
        "retail_day_usage_v1/deadbeef/7/cafebabe/86400000",
        "retail_day_monetary_operation_v1/deadbeef/cafebabe",
        "sc",
        "sc/0123456789abcdef/counter",
        "da_ingest_quota_v1",
        "da_ingest_quota_v1/authority/deadbeef",
        "faucet_claim_consumed_v1",
        "faucet_claim_consumed_v1/deadbeef",
        "merge_execution_batch_applied_1_deadbeef",
        "merge_execution_lane_applied_1_2_3_deadbeef",
        "merge_lane_frontier_v1",
        "merge_lane_frontier_v1_1_2_deadbeef",
        "queue_plan_admission_v2_deadbeef_cafebabe",
        "queue_plan_pending_obligation_v1_deadbeef_cafebabe",
        "queue_plan_pending_route_member_v1_0_0_deadbeef_cafebabe",
        "queue_plan_pending_signed_alias_member_v1_deadbeef_cafebabe_deadbeef",
        "queue_plan_signed_alias_terminal_v1_deadbeef_cafebabe",
        "nexus_fee_receipt_settled_deadbeef",
        "nexus_fee_settlement_settled_1_2_3_deadbeef",
        "sealed_tx_commitment_deadbeef",
    ] {
        assert_eq!(
            CoreHost::contract_state_namespace_access(key),
            ContractStateNamespaceAccess::OpaqueSystem,
            "{key} must remain opaque to generic contract state syscalls"
        );
    }
    for key in [
        "pkdeploy_verified_lane_relay",
        "pkdeploy_verified_lane_relay_1_2_3_deadbeef",
        "pkdeploy_verified_nexus_fee_budget_deadbeef",
        "pkdeploy_verified_fee_sponsor_vault_allocation",
        "pkdeploy_verified_fee_sponsor_vault_allocation_deadbeef",
        "pkdeploy_fee_sponsor_vault_allocation_usage",
        "pkdeploy_fee_sponsor_vault_allocation_usage_deadbeef",
        "pkdeploy_fee_sponsor_vault_allocation_settled_usage",
        "pkdeploy_fee_sponsor_vault_allocation_settled_usage_deadbeef",
        "VerifiedLaneRelays",
        "VerifiedLaneRelays/deadbeef",
    ] {
        assert_eq!(
            CoreHost::contract_state_namespace_access(key),
            ContractStateNamespaceAccess::ReadOnlySystem,
            "{key} is public contract state but must remain native-authored"
        );
    }
    for key in [
        "retail_day_policy_v1x/deadbeef",
        "retail_day_activation_v1x/deadbeef",
        "retail_day_identity_v1x/deadbeef",
        "retail_day_usage_v1x/deadbeef",
        "retail_day_monetary_operation_v1x/deadbeef",
        "scatter/counter",
        "da_ingest_quota_v1x",
        "faucet_claim_consumed_v1x",
        "merge_lane_frontier_v1x",
        "queue_plan_admission_v2x",
        "queue_plan_pending_obligation_v1x",
        "queue_plan_pending_route_member_v1x",
        "queue_plan_pending_signed_alias_member_v1x",
        "queue_plan_signed_alias_terminal_v1x",
        "pkdeploy_verified_lane_relayx",
        "pkdeploy_verified_fee_sponsor_vault_allocationx",
        "pkdeploy_fee_sponsor_vault_allocation_usagex",
        "pkdeploy_fee_sponsor_vault_allocation_settled_usagex",
        "counter",
    ] {
        assert_eq!(
            CoreHost::contract_state_namespace_access(key),
            ContractStateNamespaceAccess::User,
            "delimiter-aware matching must not reserve similarly named user state"
        );
    }
}

#[test]
fn retail_daily_state_paths_reject_generic_read_write_and_delete_admission() {
    for root in [
        iroha_data_model::escrow::scoped::SCOPE_ROOT,
        crate::state::retail_daily_limit_state::POLICY_ROOT,
        crate::state::asset_fi::FI_ROOT,
        crate::state::asset_fi::ATTESTATION_ROOT,
        crate::state::asset_fi::LINK_ROOT,
        crate::state::asset_fi::RECEIPT_ROOT,
        crate::state::asset_uid_enrollment::ENROLLMENT_ROOT,
        crate::state::asset_uid_enrollment::SYSTEM_ROOT,
        crate::state::asset_uid_reader::READER_ROOT,
        crate::state::retail_daily_limit_state::ACTIVATION_ROOT,
        crate::state::retail_daily_limit_state::IDENTITY_ROOT,
        crate::state::retail_daily_limit_state::USAGE_ROOT,
        crate::state::retail_daily_limit_state::MONETARY_OPERATION_ROOT,
    ] {
        let path: StatePath = format!("{root}deadbeef/7")
            .parse()
            .expect("bounded native retail path");
        assert!(
            matches!(
                (
                    &(CoreHost::ensure_contract_state_read_allowed(&path)),
                    &(ivm::VMError::Trap(VmTrap::PermissionDenied))
                ),
                (
                    Err(ivm::VMError::Trap(VmTrap::PermissionDenied)),
                    ivm::VMError::Trap(VmTrap::PermissionDenied)
                )
            ),
            "raw and contract-scoped STATE_GET/SCAN must hide {path}"
        );
        assert!(
            matches!(
                (
                    &(CoreHost::ensure_contract_state_write_allowed(&path)),
                    &(ivm::VMError::Trap(VmTrap::PermissionDenied))
                ),
                (
                    Err(ivm::VMError::Trap(VmTrap::PermissionDenied)),
                    ivm::VMError::Trap(VmTrap::PermissionDenied)
                )
            ),
            "raw and contract-scoped STATE_SET/DEL must reject {path}"
        );
    }
}
#[test]
fn verified_fee_sponsor_state_is_readable_but_not_generically_mutable() {
    let paths = [
        format!(
            "{VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_STATE_KEY_PREFIX}_{}",
            "11".repeat(32)
        ),
        format!(
            "{VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_USAGE_STATE_KEY_PREFIX}_{}",
            "22".repeat(32)
        ),
        format!(
            "{VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_SETTLED_USAGE_STATE_KEY_PREFIX}_{}",
            "33".repeat(32)
        ),
    ]
    .map(|key| key.parse::<StatePath>().expect("fee sponsor system key"));
    let value = norito::to_bytes(&42_u64).expect("encode public record fixture");
    let mut world = World::new();
    for path in &paths {
        world
            .smart_contract_state
            .insert(path.clone(), value.clone());
    }
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query);
    super::pointer_abi_tests::establish_authenticated_axt_ledger_time(&state, 1);
    let mut host =
        CoreHost::from_state(fixture_account("alice"), &state).expect("canonical state snapshots");
    host.set_local_contract_debug_execution();
    let mut vm = IVM::new(100_000);
    for path in &paths {
        let path_ptr = store_state_path_tlv(&mut vm, path);
        vm.set_register(10, path_ptr);
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm)
            .expect("verified fee sponsor state remains readable");
        let value_tlv = vm
            .memory
            .validate_tlv(vm.register(10))
            .expect("verified fee sponsor value TLV");
        assert_eq!(
            norito::decode_from_bytes::<u64>(value_tlv.payload)
                .expect("decode public fee sponsor record"),
            42
        );
        let forged = norito::to_bytes(&99_u64).expect("encode forged record fixture");
        let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &forged);
        vm.set_register(10, path_ptr);
        vm.set_register(11, value_ptr);
        assert!(
            matches!(
                (
                    &(host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm)),
                    &(ivm::VMError::Trap(VmTrap::PermissionDenied))
                ),
                (
                    Err(ivm::VMError::Trap(VmTrap::PermissionDenied)),
                    ivm::VMError::Trap(VmTrap::PermissionDenied)
                )
            ),
            "{path} must be native-authored"
        );
        vm.set_register(10, path_ptr);
        assert!(
            matches!(
                (
                    &(host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm)),
                    &(ivm::VMError::Trap(VmTrap::PermissionDenied))
                ),
                (
                    Err(ivm::VMError::Trap(VmTrap::PermissionDenied)),
                    ivm::VMError::Trap(VmTrap::PermissionDenied)
                )
            ),
            "{path} must not be deleted generically"
        );
    }
    assert!(
        host.durable_state_overlay.is_empty(),
        "rejected fee sponsor state mutations must not be staged"
    );
}
#[test]
fn state_syscall_unscoped_overlay_overrides_base_value_without_context() {
    let mut world = World::new();
    let path: StatePath = "counter".parse().unwrap();
    world.smart_contract_state.insert(
        path.clone(),
        norito::to_bytes(&7_u64).expect("encode base state value"),
    );
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query);
    super::pointer_abi_tests::establish_authenticated_axt_ledger_time(&state, 1);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::from_state(authority, &state).expect("canonical state snapshots");
    host.set_local_contract_debug_execution();
    let mut vm = IVM::new(10_000);
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let value_ptr = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &norito::to_bytes(&22_u64).expect("encode overlay state value"),
    );
    vm.set_register(10, path_ptr);
    vm.set_register(11, value_ptr);
    assert_eq!(
        (host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm))
            .expect("expected successful VM operation"),
        test_state_value_gas(
            &path,
            norito::to_bytes(&22_u64)
                .expect("encode overlay state value")
                .len()
        ),
        "STATE_SET should stage an unscoped overlay value without runtime context"
    );
    vm.set_register(10, path_ptr);
    assert_eq!(
        (host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm))
            .expect("expected successful VM operation"),
        test_state_value_gas(
            &path,
            norito::to_bytes(&22_u64)
                .expect("encode overlay state value")
                .len()
        ),
        "unscoped overlay should override the persisted base value"
    );
    let tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("overlay state tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let value: u64 = norito::decode_from_bytes(tlv.payload).expect("decode overlay state");
    assert_eq!(value, 22);
    let overlay = host.drain_durable_state_overlay();
    let stored = overlay
        .get(&path)
        .and_then(Option::as_ref)
        .expect("unscoped overlay entry");
    let stored_value: u64 =
        norito::decode_from_bytes(stored).expect("decode raw persisted overlay state");
    assert_eq!(stored_value, 22);
}
#[test]
fn state_syscall_unscoped_delete_shadows_base_value_without_context() {
    let mut world = World::new();
    let path: StatePath = "counter".parse().unwrap();
    world.smart_contract_state.insert(
        path.clone(),
        norito::to_bytes(&7_u64).expect("encode base state value"),
    );
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query);
    super::pointer_abi_tests::establish_authenticated_axt_ledger_time(&state, 1);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::from_state(authority, &state).expect("canonical state snapshots");
    host.set_local_contract_debug_execution();
    let mut vm = IVM::new(10_000);
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    vm.set_register(10, path_ptr);
    assert_eq!(
        (host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm))
            .expect("expected successful VM operation"),
        test_state_path_gas(&path),
        "STATE_DEL should stage an unscoped tombstone without runtime context"
    );
    vm.set_register(10, path_ptr);
    assert_eq!(
        (host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm))
            .expect("expected successful VM operation"),
        test_state_path_gas(&path),
        "unscoped tombstone should shadow the persisted base value"
    );
    assert_eq!(vm.register(10), 0);
    let overlay = host.drain_durable_state_overlay();
    assert_eq!(
        overlay.len(),
        1,
        "unscoped delete should only record one tombstone"
    );
    assert_eq!(overlay.get(&path), Some(&None));
}
#[test]
fn generic_ivm_host_rejects_all_durable_state_access() {
    let authority: AccountId = fixture_account("alice");
    for prefix in [
        "sc",
        crate::smartcontracts::code::CONTRACT_LIFECYCLE_STATE_PREFIX,
        "sns",
        "sealed",
        "system",
    ] {
        let mut host = CoreHost::new(authority.clone());
        host.set_generic_execution();
        let mut vm = IVM::new(10_000);
        let suffix = if prefix == "sc" { "/secret" } else { "" };
        let reserved_path: StatePath = format!("{prefix}/{}{suffix}", "00".repeat(Hash::LENGTH))
            .parse()
            .expect("valid reserved state path");
        let path_ptr = store_state_path_tlv(&mut vm, &reserved_path);
        let value_ptr = store_tlv(
            &mut vm,
            PointerType::NoritoBytes,
            &norito::to_bytes(&7_u64).expect("encode state value"),
        );
        vm.set_register(10, path_ptr);
        vm.set_register(11, value_ptr);
        assert!(
            matches!((&(host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm)), &(ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed {
                syscall: ivm_sys::SYSCALL_STATE_SET,
            }))), (Err(ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed{syscall:__actual_0})), ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed{syscall:__expected_0})) if __actual_0 == __expected_0),
            "generic IVM must not write `{prefix}`"
        );
        assert!(host.durable_state_overlay.is_empty());
        vm.set_register(10, path_ptr);
        assert!(
            matches!((&(host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm)), &(ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed {
                syscall: ivm_sys::SYSCALL_STATE_GET,
            }))), (Err(ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed{syscall:__actual_0})), ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed{syscall:__expected_0})) if __actual_0 == __expected_0),
            "generic IVM must not read `{prefix}`"
        );
        vm.set_register(10, path_ptr);
        assert!(
            matches!((&(host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm)), &(ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed {
                syscall: ivm_sys::SYSCALL_STATE_DEL,
            }))), (Err(ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed{syscall:__actual_0})), ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed{syscall:__expected_0})) if __actual_0 == __expected_0),
            "generic IVM must not tombstone `{prefix}`"
        );
        let reserved_prefix: StatePath = prefix.parse().expect("valid reserved state prefix");
        let prefix_ptr = store_state_path_tlv(&mut vm, &reserved_prefix);
        vm.set_register(10, prefix_ptr);
        vm.set_register(11, 0);
        vm.set_register(12, ivm_sys::STATE_SCAN_MAX_ITEMS_V1);
        assert!(
            matches!((&(host.syscall(ivm_sys::SYSCALL_STATE_SCAN, &mut vm)), &(ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed {
                syscall: ivm_sys::SYSCALL_STATE_SCAN,
            }))), (Err(ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed{syscall:__actual_0})), ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed{syscall:__expected_0})) if __actual_0 == __expected_0),
            "generic IVM must not enumerate `{prefix}`"
        );
    }
}

#[test]
fn state_get_reserves_exact_available_gas_for_base_overlay_miss_and_tombstone() {
    use ivm::state_value::{
        StateValueAtomV1, StateValueKindV1, StateValueNodeV1, StateValueRecordV1,
        StateValueSchemaV1, state_value_schema_hash_v1,
    };
    let path: StatePath = "small".parse().expect("state path");
    let schema = StateValueSchemaV1 {
        nodes: vec![StateValueNodeV1::Leaf(StateValueKindV1::Bool)],
    };
    let value = norito::to_bytes(&StateValueRecordV1 {
        schema_hash: state_value_schema_hash_v1(&norito::to_bytes(&schema).expect("state schema")),
        atoms: vec![StateValueAtomV1::Bool(true)],
    })
    .expect("canonical state value");
    let syscall = encoding::wide::encode_scall(ivm_sys::SYSCALL_STATE_GET);
    let program = build_authenticated_test_contract_program_with_states(
        &syscall.to_le_bytes(),
        false,
        vec![ivm::EmbeddedStateDescriptor {
            name: path.to_string(),
            ty: ivm::EmbeddedStateType::Bool,
        }],
    );
    let code_offset = crate::ivm_test_support::parse_declared(&program)
        .expect("parse program")
        .code_offset;
    let instruction_gas = program[code_offset..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| ivm::gas::cost_of(u32::from_le_bytes(*word)).unwrap())
        .sum::<u64>();
    // The authenticated fixture returns one Unit table slot. Its schema node and
    // word validation are charged separately from the emitted JALR instruction.
    let return_table_gas = ivm::call_gas::NODE + ivm::call_gas::WORD;
    let root_table_gas = authenticated_test_probe_setup_gas()
        - authenticated_test_probe_prologue()
            .into_iter()
            .map(|word| ivm::gas::cost_of(word).unwrap())
            .sum::<u64>();
    for source in ["base", "overlay", "missing", "tombstone"] {
        for affordable in [false, true] {
            let present = matches!(source, "base" | "overlay");
            let actual = test_state_value_gas(&path, if present { value.len() } else { 0 });
            let limit = if affordable {
                root_table_gas + instruction_gas + return_table_gas + actual + 7
            } else {
                authenticated_test_probe_setup_gas() + ivm::gas::cost_of(syscall).unwrap() + actual
                    - 1
            };
            assert!(limit < ivm_sys::STATE_MAX_VALUE_BYTES as u64);
            let mut host = local_contract_host(fixture_account("alice")).with_access_logging();
            if matches!(source, "base" | "overlay" | "tombstone") {
                host.durable_state_base.insert(path.clone(), value.clone());
            }
            if source == "overlay" {
                host.durable_state_base.insert(path.clone(), vec![0xff]);
                host.durable_state_overlay
                    .insert(path.clone(), Some(value.clone()));
            } else if source == "tombstone" {
                host.durable_state_overlay.insert(path.clone(), None);
            }
            let base_before = host.durable_state_base.clone();
            let overlay_before = host.durable_state_overlay.clone();
            let mut vm = IVM::new(limit);
            vm.load_program_for_profile(
                &program,
                crate::ivm_test_support::declared_profile(&program),
            )
            .expect("load actual authenticated read program");
            let path_ptr = store_state_path_tlv(&mut vm, &path);
            vm.set_register(14, path_ptr);
            vm.set_register(15, 0xfeed);
            let input_before = store_tlv(&mut vm, PointerType::Blob, b"before");
            let result = vm.run_with_host(&mut host);
            assert_eq!(host.durable_state_base, base_before);
            assert_eq!(host.durable_state_overlay, overlay_before);
            assert!(host.queued.is_empty());
            if affordable {
                result.expect("the exact bounded read fits the original caller's gas");
                assert_eq!(vm.remaining_gas(), 7);
                assert!(host.state_access_log.read_keys.contains(path.as_ref()));
                let output = authenticated_test_probe_result(&vm);
                if present {
                    let tlv = vm.validate_tlv(output).expect("canonical read output");
                    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
                    assert_eq!(tlv.payload, value.as_slice());
                } else {
                    assert_eq!(output, 0);
                }
            } else {
                assert!(matches!(
                    (&(result), &(ivm::VMError::Trap(VmTrap::OutOfGas))),
                    (
                        Err(ivm::VMError::Trap(VmTrap::OutOfGas)),
                        ivm::VMError::Trap(VmTrap::OutOfGas)
                    )
                ));
                assert_eq!(vm.register(10), path_ptr);
                assert_eq!(vm.register(11), 0xfeed);
                assert!(host.state_access_log.read_keys.is_empty());
                assert!(host.state_access_log.durable_read_paths.is_empty());
                assert_eq!(vm.remaining_gas(), if present { 0 } else { actual - 1 });
                let input_after = store_tlv(&mut vm, PointerType::Blob, b"after");
                let before_len = make_tlv(PointerType::Blob as u16, b"before").len() as u64;
                assert_eq!(input_after, input_before + before_len.next_multiple_of(8));
            }
        }
    }
}

/// The activation receipts carry authority. Every key a deployed contract writes is scoped to its
/// own namespace, and a path its interface does not declare is refused outright. Generic programs
/// cannot reach these syscalls at all
/// (`generic_summary_rejects_contract_only_syscalls_with_stable_reason`).
#[test]
fn a_contract_spelling_an_activation_receipt_never_reaches_it() {
    let declared: StatePath = "declared_user_key".parse().unwrap();
    for text in [
        "runtime/taira_time_ironwood/certificate",
        "runtime/taira_keyed_state/kernel_adoption/certificate",
        "runtime/taira_keyed_state/profile_cutover/certificate",
        "runtime/taira_read_scope/certificate",
        "runtime/taira_parliament_bootstrap/certificate",
        crate::runtime::lifecycle_activation::taira_migration::CERTIFICATE_PATH,
        "runtime/parliament_candidate_activation/grant",
        "runtime/parliament_candidate_activation/certificate",
        "sorafs/repair/certificate",
    ] {
        let receipt: StatePath = text.parse().unwrap();
        let mut host = custody_namespace_scoped_host();
        let scoped = host
            .scoped_durable_state_path(&receipt)
            .unwrap()
            .expect("a contract's keys are always scoped");
        let scoped: &str = scoped.as_ref();
        assert!(
            scoped.starts_with("sc/") && scoped.ends_with(&format!("/{text}")),
            "{scoped}",
        );
        let mut vm = custody_namespace_vm(std::slice::from_ref(&declared));
        let path_ptr = store_state_path_tlv(&mut vm, &receipt);
        let value = norito::to_bytes(&7_u64).expect("encode state value");
        let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &value);
        for syscall in [ivm_sys::SYSCALL_STATE_SET, ivm_sys::SYSCALL_STATE_DEL] {
            vm.set_register(10, path_ptr);
            vm.set_register(11, value_ptr);
            host.syscall(syscall, &mut vm)
                .expect_err("an undeclared path is refused");
            assert!(host.durable_state_overlay.is_empty(), "{text}");
        }
    }
}

/// An application poll keeps its board and ballots under one native prefix of the contract
/// namespace. A raw program cannot name such a row, a deployed contract that spells it stays
/// under its own address digest, and a retained write to it needs the authorization of the
/// contract that owns the row, which none can be: the prefix is no address digest.
#[test]
fn no_contract_reaches_an_application_poll_row() {
    let id = "07".repeat(32);
    for text in [
        format!("sc/application_poll_v1/{id}"),
        format!("sc/application_poll_v1/{id}/{id}"),
    ] {
        let row: StatePath = text.parse().unwrap();
        assert!(matches!(
            CoreHost::new(fixture_account("alice")).scoped_durable_state_path(&row),
            Err(ivm::VMError::Trap(VmTrap::PermissionDenied))
        ));
        assert!(CoreHost::ensure_contract_state_read_allowed(&row).is_err());
        assert!(CoreHost::ensure_contract_state_write_allowed(&row).is_err());
        assert!(HostExecutionArtifacts::durable_path_requires_authorization(
            &row
        ));
        let scoped = custody_namespace_scoped_host()
            .scoped_durable_state_path(&row)
            .unwrap()
            .expect("a contract's keys are always scoped");
        let scoped: &str = scoped.as_ref();
        let owner = scoped
            .strip_prefix("sc/")
            .and_then(|suffix| suffix.strip_suffix(&format!("/{text}")))
            .expect("the contract's own segment precedes the spelled row");
        assert!(
            owner.len() == 64 && owner.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "{scoped}"
        );
    }
}

#[test]
fn parliament_citizen_restrictions_reject_artifacts_and_generic_writes() {
    for suffix in ["", "/slashed_until_ms/00", "/suspended_until_ms/00"] {
        let path: StatePath = format!("sc/native/parliament_citizen_v1{suffix}")
            .parse()
            .unwrap();
        assert!(validate_reserve_durable_state_path(&path).is_err());
        assert!(CoreHost::ensure_contract_state_write_allowed(&path).is_err());
        assert!(CoreHost::ensure_contract_state_read_allowed(&path).is_err());
    }
    let other: StatePath = "sc/native/parliament_citizen_v1x/key".parse().unwrap();
    assert!(validate_reserve_durable_state_path(&other).is_ok());
}

#[test]
fn native_payment_return_allowance_rejects_durable_artifacts_and_generic_calls() {
    for text in [
        "sc/native/payment_return_v1",
        "sc/native/payment_return_v1/paid",
    ] {
        let path: StatePath = text.parse().unwrap();
        assert!(validate_reserve_durable_state_path(&path).is_err());
        assert!(CoreHost::ensure_contract_state_read_allowed(&path).is_err());
        assert!(CoreHost::ensure_contract_state_write_allowed(&path).is_err());
    }
    let other: StatePath = "sc/native/payment_return_v1x/paid".parse().unwrap();
    assert!(validate_reserve_durable_state_path(&other).is_ok());
}

#[test]
fn escrow_scope_rejects_forged_generic_durable_writes_and_deletes() {
    for text in [
        "sc/native/asset_escrow_scope_v1",
        "sc/native/asset_escrow_scope_v1/asset/incarnation",
    ] {
        let path: StatePath = text.parse().unwrap();
        assert!(validate_reserve_durable_state_path(&path).is_err());
    }
    let unrelated: StatePath = "unrelated_user_scope/value".parse().unwrap();
    assert!(validate_reserve_durable_state_path(&unrelated).is_ok());
}

#[test]
fn native_multisig_state_is_opaque_and_cannot_be_replaced_by_durable_artifacts() {
    for text in [
        "multisig",
        "multisig/proposal/account/id",
        "multisig/proposal-terminal/account/id",
    ] {
        let path: StatePath = text.parse().unwrap();
        assert!(validate_reserve_durable_state_path(&path).is_err());
        let mut host = local_contract_host(fixture_account("alice"));
        let mut vm = IVM::new(10_000);
        let ptr = store_state_path_tlv(&mut vm, &path);
        let value = norito::to_bytes(&7_u64).unwrap();
        let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &value);
        for syscall in [
            ivm_sys::SYSCALL_STATE_GET,
            ivm_sys::SYSCALL_STATE_SET,
            ivm_sys::SYSCALL_STATE_DEL,
        ] {
            vm.set_register(10, ptr);
            vm.set_register(11, value_ptr);
            assert!(matches!(
                host.syscall(syscall, &mut vm),
                Err(ivm::VMError::Trap(VmTrap::PermissionDenied))
            ));
            assert!(host.durable_state_overlay.is_empty());
        }
    }
    let adjacent: StatePath = "multisignature/user".parse().unwrap();
    assert!(validate_reserve_durable_state_path(&adjacent).is_ok());
}

#[test]
fn fi_receipt_physical_namespace_is_opaque_without_reserving_old_logical_keys() {
    for text in [
        "sc/native/asset_fi_transfer_receipt_v1",
        "sc/native/asset_fi_transfer_receipt_v1/definition/account/call/0",
    ] {
        let path: StatePath = text.parse().unwrap();
        let mut host = local_contract_host(fixture_account("alice"));
        let mut vm = IVM::new(10_000);
        let ptr = store_state_path_tlv(&mut vm, &path);
        let value = norito::to_bytes(&7_u64).unwrap();
        let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &value);
        for syscall in [
            ivm_sys::SYSCALL_STATE_GET,
            ivm_sys::SYSCALL_STATE_HAS,
            ivm_sys::SYSCALL_STATE_LEN,
            ivm_sys::SYSCALL_STATE_SET,
            ivm_sys::SYSCALL_STATE_DEL,
        ] {
            vm.set_register(10, ptr);
            vm.set_register(11, value_ptr);
            assert!(matches!(
                host.syscall(syscall, &mut vm),
                Err(ivm::VMError::Trap(VmTrap::PermissionDenied))
            ));
        }
        assert!(host.durable_state_overlay.is_empty());
    }
    // These are ordinary logical names, not aliases for native receipt storage.
    // Local-debug mode exercises namespace admission without claiming a deployed
    // contract capability. Normal runtime scope/authorization checks stay intact.
    for text in [
        "asset_fi_transfer_receipt_v1",
        "asset_fi_transfer_receipt_v1/definition/account/call/0",
    ] {
        let path: StatePath = text.parse().unwrap();
        let mut host = local_contract_host(fixture_account("alice"));
        let mut vm = IVM::new(10_000);
        let ptr = store_state_path_tlv(&mut vm, &path);
        vm.set_register(10, ptr);
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm).unwrap();
        assert_eq!(
            vm.register(10),
            0,
            "absent ordinary key stays a successful miss"
        );
        let bytes = norito::to_bytes(&7_u64).unwrap();
        let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &bytes);
        vm.set_register(10, ptr);
        vm.set_register(11, value_ptr);
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm).unwrap();
        vm.set_register(10, ptr);
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm).unwrap();
        assert_eq!(
            vm.memory.validate_tlv(vm.register(10)).unwrap().payload,
            bytes.as_slice()
        );
        vm.set_register(10, ptr);
        host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm).unwrap();
        assert_eq!(host.durable_state_overlay.get(&path), Some(&None));
    }
}

#[test]
fn sealed_commitment_namespace_refuses_generic_set_and_delete() {
    let mut host = local_contract_host(fixture_account("alice"));
    let mut vm = IVM::new(10_000);
    let path: StatePath = format!("sealed_tx_commitment_{}", "ab".repeat(32))
        .parse()
        .unwrap();
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let value_ptr = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &norito::to_bytes(&7_u64).unwrap(),
    );
    for syscall in [ivm_sys::SYSCALL_STATE_SET, ivm_sys::SYSCALL_STATE_DEL] {
        vm.set_register(10, path_ptr);
        vm.set_register(11, value_ptr);
        assert!(matches!(
            host.syscall(syscall, &mut vm),
            Err(ivm::VMError::Trap(VmTrap::PermissionDenied))
        ));
        assert!(host.durable_state_overlay.is_empty());
    }
}
