#[test]
fn set_verifying_keys_rejects_readiness_claim_and_unsupported_backend_labels() {
    crate::test_alias::ensure();
    for (backend, backend_tag) in [
        ("halo2/ipa:production-ready", BackendTag::Halo2IpaPasta),
        ("halo2/ipa:mainnet-complete", BackendTag::Halo2IpaPasta),
        ("stark/fri/audit-signoff", BackendTag::Stark),
        ("halo2/unknown-native-v1", BackendTag::Halo2IpaPasta),
        ("stark/fri/random-profile", BackendTag::Stark),
    ] {
        let mut record = vk_rehydration_record(backend, &format!("{backend}:test-circuit"));
        record.backend = backend_tag;
        record.curve = if backend_tag == BackendTag::Stark {
            "goldilocks"
        } else {
            "pallas"
        }
        .to_owned();
        assert_vk_rehydration_rejected(
            backend,
            "vk",
            record,
            &format!("case {backend} must be rejected before reaching IVM verification"),
        );
    }
}

#[test]
fn state_syscall_works_without_access_logging() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut host = local_contract_host(authority);
    let mut vm = IVM::new(10_000);

    let path: StatePath = "counter".parse().unwrap();
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let value_bytes = u64_state_bytes(1_u64, "encode state value");
    let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &value_bytes);
    set_state_write_registers(&mut vm, path_ptr, value_ptr);

    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Ok(test_state_value_gas(&path, value_bytes.len())),
        "STATE_SET should succeed without access logging"
    );
    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_state_value_gas(&path, value_bytes.len())),
        "STATE_GET should succeed without access logging"
    );
    let value = decode_u64_state_output(&vm, "state get tlv", "decode state value");
    assert_eq!(value, 1);
}

#[test]
fn state_set_budget_exhaustion_traps_without_staging_a_write() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut host = local_contract_host(authority);
    host.restrict_output_limits(HostOutputLimits::new(0, u64::MAX));
    let mut vm = IVM::new(10_000);

    let path: StatePath = "counter".parse().expect("valid state path");
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let value_bytes = u64_state_bytes(1_u64, "encode state value");
    let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &value_bytes);
    set_state_write_registers(&mut vm, path_ptr, value_ptr);

    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Err(ivm::VMError::HostOutputBudgetExceeded {
            resource: ivm::HostOutputResource::Items,
            attempted: 1,
            limit: 0,
        })
    );
    assert!(
        host.durable_state_overlay.is_empty(),
        "a rejected durable write must not be staged"
    );
}

#[test]
fn contract_state_namespace_access_covers_consensus_owned_prefixes() {
    for key in [
        "sc",
        "sc/0123456789abcdef/counter",
        "merge_execution_batch_applied_1_deadbeef",
        "merge_execution_lane_applied_1_2_3_deadbeef",
        "merge_lane_frontier_v1",
        "merge_lane_frontier_v1_1_2_deadbeef",
        "queue_plan_admission_v2_deadbeef_cafebabe",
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
        "offline_device_attestation_policy",
        "offline_device_attestation_policy/platform-roots",
        "kagemusha_online_registration_v1_deadbeef",
        "kagemusha_online_registration_v2_deadbeef",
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
        "scatter/counter",
        "merge_lane_frontier_v1x",
        "queue_plan_admission_v2x",
        "offline_device_attestation_policyx",
        "kagemusha_online_registration_v1x",
        "kagemusha_online_registration_v2x",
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
fn state_syscalls_cannot_forge_delete_or_disclose_queue_plan_admission_marker() {
    crate::test_alias::ensure();
    let marker: StatePath = format!(
        "queue_plan_admission_v2_{}_{}",
        "ab".repeat(Hash::LENGTH),
        "cd".repeat(Hash::LENGTH)
    )
    .parse()
    .expect("QueuePlan admission marker key");
    let authority: AccountId = fixture_account("alice");
    let contract =
        derive_fixture_contract_address(&authority, 178).expect("derive adversarial contract");
    let mut host = CoreHost::new(authority);
    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract,
        Some("adversarial::queue_plan_registry"),
        "main",
    )));
    let mut vm = IVM::new(10_000);
    let code = ivm::encoding::wide::encode_halt().to_le_bytes();
    vm.load_program(&build_authenticated_test_contract_program_with_states(
        &code,
        0,
        false,
        vec![ivm::EmbeddedStateDescriptor {
            name: marker.to_string(),
            ty: ivm::EmbeddedStateType::Bytes,
        }],
    ))
    .expect("load self-describing adversarial QueuePlan contract");
    let path_ptr = store_state_path_tlv(&mut vm, &marker);
    let forged = u64_state_bytes(999_u64, "encode forged marker fixture");
    let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &forged);

    set_state_write_registers(&mut vm, path_ptr, value_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Err(ivm::VMError::PermissionDenied),
        "STATE_SET must reject a QueuePlan registry marker before contract scoping"
    );
    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm),
        Err(ivm::VMError::PermissionDenied),
        "STATE_DEL must not create a QueuePlan registry tombstone"
    );
    for syscall in [
        ivm_sys::SYSCALL_STATE_GET,
        ivm_sys::SYSCALL_STATE_HAS,
        ivm_sys::SYSCALL_STATE_LEN,
    ] {
        vm.set_register(10, path_ptr);
        assert_eq!(
            host.syscall(syscall, &mut vm),
            Err(ivm::VMError::PermissionDenied),
            "QueuePlan registry markers must remain opaque"
        );
    }
    assert!(
        host.durable_state_overlay.is_empty(),
        "rejected QueuePlan registry access must not retain a raw or scoped write"
    );
}

#[test]
fn state_syscalls_cannot_forge_delete_or_disclose_merge_lane_frontier() {
    crate::test_alias::ensure();
    let frontier: StatePath = format!("merge_lane_frontier_v1_7_11_{}", "ab".repeat(32))
        .parse()
        .expect("frontier marker key");
    let authority: AccountId = fixture_account("alice");
    let contract = derive_fixture_contract_address(&authority, 177).expect("derive contract");
    let context = fixture_contract_context(contract, Some("adversarial::frontier"), "attack");
    let scoped_frontier = scoped_test_state_path(&authority, &context, &frontier);
    let physical_frontier = frontier.clone();

    let persisted = u64_state_bytes(77_u64, "encode persisted marker fixture");
    let legacy_scoped = u64_state_bytes(88_u64, "encode legacy scoped shadow");
    let mut world = World::new();
    world
        .smart_contract_state
        .insert(physical_frontier.clone(), persisted.clone());
    world
        .smart_contract_state
        .insert(scoped_frontier.clone(), legacy_scoped.clone());
    let state = test_state(world);
    let mut host = local_contract_host_from_state(authority, &state);
    host.set_contract_runtime_context(Some(context));

    let interface = ivm::EmbeddedContractInterfaceV1 {
        seiyaku_name: "AdversarialFrontier".to_owned(),
        compiler_fingerprint: "iroha-core-host-tests".to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
            name: "attack".to_owned(),
            kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: Some("CanAttack".to_owned()),
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
            entry_pc: 0,
        }],
        states: vec![ivm::EmbeddedStateDescriptor {
            name: frontier.to_string(),
            ty: ivm::EmbeddedStateType::Bytes,
        }],
        error_codes: Vec::new(),
    };
    let mut program = ivm::ProgramMetadata::default().encode();
    program.extend_from_slice(&interface.encode_section());
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let mut vm = IVM::new(10_000);
    vm.load_program(&program)
        .expect("load self-describing adversarial contract");
    let path_ptr = store_state_path_tlv(&mut vm, &frontier);
    let forged = u64_state_bytes(999_u64, "encode forged marker fixture");
    let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &forged);

    set_state_write_registers(&mut vm, path_ptr, value_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Err(ivm::VMError::PermissionDenied),
        "STATE_SET must reject the logical system key before creating a scoped shadow"
    );
    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm),
        Err(ivm::VMError::PermissionDenied),
        "STATE_DEL must not create either a scoped tombstone or its legacy raw tombstone"
    );
    assert!(
        !host.durable_state_overlay.contains_key(&physical_frontier),
        "the raw consensus marker must not be staged for mutation"
    );
    assert!(
        !host.durable_state_overlay.contains_key(&scoped_frontier),
        "the scoped fallback path must not be staged for mutation"
    );
    assert_eq!(
        host.durable_state_base.get(&physical_frontier),
        Some(&persisted),
        "the host's durable snapshot must retain the exact consensus marker"
    );
    assert_eq!(
        host.durable_state_base.get(&scoped_frontier),
        Some(&legacy_scoped),
        "a pre-guard scoped shadow remains physically stored but inaccessible"
    );

    let mut generic_host =
        CoreHost::from_state(fixture_account("bob"), &state).expect("canonical state snapshots");
    set_state_write_registers(&mut vm, path_ptr, value_ptr);
    assert_eq!(
        generic_host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Err(ivm::VMError::GenericSyscallNotAllowed {
            syscall: ivm_sys::SYSCALL_STATE_SET,
        }),
        "generic execution must reject durable-state writes before namespace dispatch"
    );
    vm.set_register(10, path_ptr);
    assert_eq!(
        generic_host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm),
        Err(ivm::VMError::GenericSyscallNotAllowed {
            syscall: ivm_sys::SYSCALL_STATE_DEL,
        }),
        "generic execution must reject durable-state deletion before namespace dispatch"
    );
    assert!(generic_host.durable_state_overlay.is_empty());

    for syscall in [
        ivm_sys::SYSCALL_STATE_GET,
        ivm_sys::SYSCALL_STATE_HAS,
        ivm_sys::SYSCALL_STATE_LEN,
    ] {
        vm.set_register(10, path_ptr);
        assert_eq!(
            host.syscall(syscall, &mut vm),
            Err(ivm::VMError::PermissionDenied),
            "opaque frontier markers must not disclose presence, length, or contents"
        );
    }

    set_state_page_registers(&mut vm, path_ptr, 0, 1);
    host.syscall(ivm_sys::SYSCALL_STATE_KEYS, &mut vm)
        .expect("opaque keys are omitted from enumeration");
    assert_eq!(vm.register(11), 0, "hidden total must exclude the marker");
    assert_eq!(vm.register(12), 0, "hidden page must exclude the marker");
    let keys_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("state key list TLV");
    let keys: Vec<StatePath> =
        norito::decode_from_bytes(keys_tlv.payload).expect("decode state key list");
    assert!(
        keys.is_empty(),
        "STATE_KEYS must not disclose the marker key"
    );

    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_COUNT, &mut vm),
        Ok(test_state_path_gas(&frontier)),
        "gas must cover the caller-visible prefix without revealing hidden marker work"
    );
    assert_eq!(
        vm.register(10),
        0,
        "STATE_COUNT must not disclose the marker"
    );
}

#[test]
fn verified_relay_contract_state_is_readable_but_not_generically_mutable() {
    crate::test_alias::ensure();
    let path: StatePath = format!("pkdeploy_verified_lane_relay_1_2_3_{}", "cd".repeat(32))
        .parse()
        .expect("verified relay state key");
    let value = u64_state_bytes(42_u64, "encode public record fixture");
    let mut world = World::new();
    world
        .smart_contract_state
        .insert(path.clone(), value.clone());
    let (mut host, mut vm) = local_alice_state_host(world, 10_000);
    let path_ptr = store_state_path_tlv(&mut vm, &path);

    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(ivm::host::state_value_gas(
            norito_blob(&path).len(),
            value.len(),
        )),
        "verified relay records are an intentional public contract surface"
    );
    let value_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("verified relay value TLV");
    assert_eq!(
        norito::decode_from_bytes::<u64>(value_tlv.payload).expect("decode public record"),
        42
    );

    let forged = u64_state_bytes(99_u64, "encode forged record fixture");
    let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &forged);
    set_state_write_registers(&mut vm, path_ptr, value_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Err(ivm::VMError::PermissionDenied)
    );
    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm),
        Err(ivm::VMError::PermissionDenied)
    );
    assert!(host.durable_state_overlay.is_empty());

    set_state_page_registers(&mut vm, path_ptr, 0, 1);
    host.syscall(ivm_sys::SYSCALL_STATE_KEYS, &mut vm)
        .expect("public verified relay keys remain enumerable");
    assert_eq!(vm.register(11), 1);
    assert_eq!(vm.register(12), 1);
    let keys_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("verified relay key list TLV");
    let keys: Vec<StatePath> =
        norito::decode_from_bytes(keys_tlv.payload).expect("decode verified relay keys");
    assert_eq!(keys, vec![path]);
}

#[test]
fn verified_fee_sponsor_state_is_readable_but_not_generically_mutable() {
    crate::test_alias::ensure();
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
    let value = u64_state_bytes(42_u64, "encode public record fixture");
    let mut world = World::new();
    for path in &paths {
        world
            .smart_contract_state
            .insert(path.clone(), value.clone());
    }
    let (mut host, mut vm) = local_alice_state_host(world, 100_000);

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

        let forged = u64_state_bytes(99_u64, "encode forged record fixture");
        let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &forged);
        set_state_write_registers(&mut vm, path_ptr, value_ptr);
        assert_eq!(
            host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
            Err(ivm::VMError::PermissionDenied),
            "{path} must be native-authored"
        );
        vm.set_register(10, path_ptr);
        assert_eq!(
            host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm),
            Err(ivm::VMError::PermissionDenied),
            "{path} must not be deleted generically"
        );
    }
    assert!(
        host.durable_state_overlay.is_empty(),
        "rejected fee sponsor state mutations must not be staged"
    );
}

#[test]
fn contract_address_bytes_roundtrip_through_typed_durable_state() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let contract_address =
        derive_fixture_contract_address(&authority, 701).expect("derive contract address");
    let source =
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/address_state_c3a93718.ko");
    let (program, _) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(source)
        .expect("compile typed bytes contract");
    let mut host = CoreHost::new(authority);
    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract_address.clone(),
        None,
        "capture",
    )));
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&program)
        .expect("load typed bytes contract");
    vm.set_register(1, vm.memory.code_len());
    vm.set_program_counter(test_contract_entry_pc(&program, "capture"))
        .expect("seek capture entrypoint");
    vm.run_with_host(&mut host)
        .expect("store contract address bytes");
    assert_eq!(host.durable_state_overlay.len(), 1);
    let stored = host
        .durable_state_overlay
        .values()
        .next()
        .and_then(Option::as_ref)
        .expect("typed durable state record");
    let path: StatePath = "Stored".parse().expect("declared scalar path");
    ivm::host::validate_declared_state_value_payload(&vm, &path, stored)
        .expect("persisted record remains schema-bound and canonical");

    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract_address.clone(),
        None,
        "read",
    )));
    let mut read_vm = IVM::new(u64::MAX);
    read_vm
        .load_program(&program)
        .expect("load typed bytes contract for readback");
    read_vm.set_register(1, read_vm.memory.code_len());
    read_vm
        .set_program_counter(test_contract_entry_pc(&program, "read"))
        .expect("seek read entrypoint");
    read_vm
        .run_with_host(&mut host)
        .expect("read canonical durable contract address bytes");

    let returned = read_vm
        .validate_tlv(read_vm.register(10))
        .expect("validate bytes return");
    assert_eq!(returned.type_id, PointerType::Blob);
    assert_eq!(returned.version, 1);
    assert_eq!(
        returned.payload,
        norito::to_bytes(&contract_address)
            .expect("encode expected contract address")
            .as_slice()
    );
}

#[test]
fn production_typed_state_map_scans_and_writes_validate_cntr() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let contract_address =
        derive_fixture_contract_address(&authority, 702).expect("derive contract address");
    let source =
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/typed_map_state_233c1a2e.ko");
    let (program, _) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(source)
        .expect("compile typed map contract");
    let mut host = CoreHost::new(authority);
    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract_address,
        None,
        "write",
    )));
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&program).expect("load typed map contract");
    vm.set_register(1, vm.memory.code_len());
    vm.set_program_counter(test_contract_entry_pc(&program, "write"))
        .expect("seek write entrypoint");
    vm.run_with_host(&mut host)
        .expect("canonical typed child write");

    let base: StatePath = "BytesMap".parse().expect("declared map base");
    let base_ptr = store_state_path_tlv(&mut vm, &base);
    set_state_page_registers(&mut vm, base_ptr, 0, ivm_sys::STATE_KEYS_MAX_ITEMS);
    host.syscall(ivm_sys::SYSCALL_STATE_KEYS, &mut vm)
        .expect("bare StateMap base is a valid scan prefix");
    assert_eq!(vm.register(11), 1);
    assert_eq!(vm.register(12), 1);
    let keys = vm.validate_tlv(vm.register(10)).expect("state-key page");
    let keys: Vec<StatePath> = norito::decode_from_bytes(keys.payload).expect("decode key page");
    assert_eq!(keys.len(), 1);

    vm.set_register(10, base_ptr);
    host.syscall(ivm_sys::SYSCALL_STATE_COUNT, &mut vm)
        .expect("bare StateMap base is a valid count prefix");
    assert_eq!(vm.register(10), 1);

    let before_overlay = host.durable_state_overlay.clone();
    let before_reads = host.state_access_log.read_keys.clone();
    let before_writes = host.state_access_log.write_keys.clone();
    let before_durable_reads = host.state_access_log.durable_read_paths.clone();
    let before_state_write_count = host.state_access_log.state_writes.len();
    vm.set_register(10, base_ptr);
    assert!(matches!(
        host.syscall(ivm_sys::SYSCALL_STATE_HAS, &mut vm),
        Err(ivm::VMError::NoritoInvalid)
    ));
    assert_eq!(host.durable_state_overlay, before_overlay);

    let bytes_record = before_overlay
        .iter()
        .find_map(|(path, value)| {
            path.as_ref()
                .contains("BytesMap/")
                .then(|| value.as_ref())
                .flatten()
        })
        .expect("compiler-emitted bytes record")
        .clone();
    let key = ivm::numeric_tlv::encode_int(&iroha_primitives::bigint::BigInt::from_i128(1))
        .expect("encode canonical map key");
    let wrong_path: StatePath = format!("IntMap/{}", hex::encode(key))
        .parse()
        .expect("canonical typed child path");
    let wrong_path_ptr = store_state_path_tlv(&mut vm, &wrong_path);
    let wrong_value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &bytes_record);
    set_state_write_registers(&mut vm, wrong_path_ptr, wrong_value_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Err(ivm::VMError::DecodeError),
        "a record for bytes must not be staged under an int declaration"
    );

    let malformed_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, b"not a state record");
    set_state_write_registers(&mut vm, wrong_path_ptr, malformed_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Err(ivm::VMError::DecodeError)
    );
    assert_eq!(host.durable_state_overlay, before_overlay);
    assert_eq!(host.state_access_log.read_keys, before_reads);
    assert_eq!(host.state_access_log.write_keys, before_writes);
    assert_eq!(
        host.state_access_log.durable_read_paths,
        before_durable_reads
    );
    assert_eq!(
        host.state_access_log.state_writes.len(),
        before_state_write_count
    );
}

#[test]
fn contract_reads_but_cannot_mutate_consensus_validation_fee_credit() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let contract_address =
        derive_fixture_contract_address(&authority, 91).expect("derive contract address");
    let context = fixture_contract_context(
        contract_address.clone(),
        Some("validation_fee::credit_reader"),
        "main",
    );
    let credit_key =
        crate::validation_fee::validation_fee_credit_state_key_for_address(&contract_address);
    let credit: Quantity = "18446744073709551616.25"
        .parse()
        .expect("canonical credit above the u64 domain");
    let mut world = World::new();
    world.smart_contract_state.insert(
        credit_key,
        crate::validation_fee::encode_validation_fee_credit_state_value(&credit)
            .expect("encode schema-bound native consensus credit"),
    );
    let state = test_state(world);

    let source = include_str!(
        "../../../../../../../fixtures/kotodama/ivm_host/validation_fee_credit_reader_1c3bc58d.ko"
    );
    let (code, _) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(source)
        .expect("compile validation-fee credit reader");
    let mut contract_host =
        CoreHost::from_state(authority.clone(), &state).expect("canonical state snapshots");
    contract_host.set_contract_runtime_context(Some(context.clone()));
    let mut contract_vm = IVM::new(u64::MAX);
    contract_vm.set_host(contract_host);
    contract_vm.load_program(&code).expect("load credit reader");
    contract_vm.set_register(1, contract_vm.memory.code_len());
    contract_vm
        .set_program_counter(test_contract_entry_pc(&code, "main"))
        .expect("select credit-reader main entrypoint");
    contract_vm.run().expect("read native consensus credit");
    let returned = contract_vm
        .validate_tlv(contract_vm.register(10))
        .expect("returned validation-fee credit must be a valid TLV");
    assert_eq!(returned.type_id, PointerType::Quantity);
    let returned = QuantityValueV1::decode_frame(returned.payload)
        .expect("decode returned validation-fee credit")
        .into_quantity();
    assert_eq!(
        returned, credit,
        "Kotodama state quantity must preserve the exact native consensus value"
    );

    let mut host = CoreHost::from_state(authority, &state).expect("canonical state snapshots");
    host.set_contract_runtime_context(Some(context));
    let mut vm = IVM::new(10_000);
    vm.load_program(&code)
        .expect("load credit-reader contract metadata for mutation checks");
    let value_ptr = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &crate::validation_fee::encode_validation_fee_credit_state_value(&Quantity::from(999_u64))
            .expect("encode forged schema-bound credit"),
    );
    for leaf in [
        crate::validation_fee::VALIDATION_FEE_CREDIT_STATE_LEAF,
        crate::validation_fee::VALIDATION_FEE_CREDIT_ASSET_STATE_LEAF,
    ] {
        let leaf: StatePath = leaf.parse().expect("reserved validation-fee credit leaf");
        let path_ptr = store_state_path_tlv(&mut vm, &leaf);
        set_state_write_registers(&mut vm, path_ptr, value_ptr);
        assert!(matches!(
            host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
            Err(ivm::VMError::PermissionDenied)
        ));
        vm.set_register(10, path_ptr);
        assert!(matches!(
            host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm),
            Err(ivm::VMError::PermissionDenied)
        ));
    }
    assert!(host.drain_durable_state_overlay().is_empty());
}

#[test]
fn encode_decode_int_syscalls_roundtrip() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority);
    let mut vm = IVM::new(10_000);

    vm.set_register(10, 42);
    let encode_gas = host
        .syscall(ivm_sys::SYSCALL_ENCODE_INT, &mut vm)
        .expect("encode int");
    let ptr = vm.register(10);
    let tlv = vm.memory.validate_tlv(ptr).expect("encode tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let encoded_len = tlv.payload.len();
    assert_eq!(encode_gas, 16 + encoded_len as u64);
    let encoded: i64 = norito::decode_from_bytes(tlv.payload).expect("decode int payload");
    assert_eq!(encoded, 42);

    vm.set_register(10, ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_DECODE_INT, &mut vm),
        Ok(16 + encoded_len as u64)
    );
    assert_eq!(vm.register(10), 42);
}

#[test]
fn json_quantity_getter_accepts_only_canonical_strings() {
    let mut host = CoreHost::new(fixture_account("alice"));
    let mut vm = IVM::new(10_000);
    let key: Name = "amount".parse().expect("amount key");
    let key_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&key));
    let json = Json::from_str_norito(r#"{"amount":"1.25"}"#).expect("quantity JSON");
    let json_ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&json));
    vm.set_register(10, json_ptr);
    vm.set_register(11, key_ptr);

    host.syscall(ivm_sys::SYSCALL_JSON_GET_QUANTITY, &mut vm)
        .expect("get quantity");
    let (some, words) = ivm::sum::read_words(
        &vm,
        vm.register(10),
        ivm::sum::SumLayoutV1::option(1).expect("quantity option layout"),
    )
    .expect("quantity option");
    assert!(some);
    let tlv = vm.memory.validate_tlv(words[0]).expect("quantity TLV");
    assert_eq!(tlv.type_id, PointerType::Quantity);
    let quantity = QuantityValueV1::decode_frame(tlv.payload)
        .expect("decode quantity")
        .into_quantity();
    assert_eq!(
        quantity,
        "1.25".parse::<Quantity>().expect("canonical quantity")
    );

    for invalid in [
        r#"{"amount":"1.2500"}"#,
        r#"{"amount":"-1"}"#,
        r#"{"amount":1.25}"#,
    ] {
        let invalid = Json::from_str_norito(invalid).expect("invalid quantity JSON shape");
        let invalid_ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&invalid));
        vm.set_register(10, invalid_ptr);
        vm.set_register(11, key_ptr);
        host.syscall(ivm_sys::SYSCALL_JSON_GET_QUANTITY, &mut vm)
            .expect("invalid quantity is Option::none");
        assert_eq!(
            ivm::sum::read_words(
                &vm,
                vm.register(10),
                ivm::sum::SumLayoutV1::option(1).expect("quantity option layout"),
            ),
            Ok((false, vec![]))
        );
    }
}

#[test]
fn state_syscall_logs_access_when_enabled() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let contract = derive_fixture_contract_address(&authority, 43).expect("derive contract");
    let context = fixture_contract_context(contract, Some("access::log"), "write_then_read");
    let mut host = local_contract_host(authority).with_access_logging();
    host.set_contract_runtime_context(Some(context));
    let mut vm = IVM::new(10_000);

    let path: StatePath = "counter".parse().unwrap();
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let value_bytes = u64_state_bytes(1_u64, "encode state value");
    let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &value_bytes);
    set_state_write_registers(&mut vm, path_ptr, value_ptr);

    host.begin_tx(&ivm::parallel::StateAccessSet::default())
        .expect("begin_tx should reset access log");
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Ok(test_state_value_gas(&path, value_bytes.len())),
        "STATE_SET should succeed when access logging is enabled"
    );
    vm.set_register(10, path_ptr);
    host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm)
        .expect("STATE_GET should log the contract-scoped path");
    let log = host.finish_tx().expect("finish_tx should return log");
    assert!(host.access_logging_supported());
    assert!(log.write_keys.contains("counter"));
    assert!(log.read_keys.contains("counter"));
    assert!(
        !log.durable_read_paths.contains("counter"),
        "contract execution must not expose the raw unscoped namespace"
    );
    let scope_prefix = host
        .durable_state_scope_prefix()
        .expect("contract runtime context creates a scope");
    assert!(
        log.durable_read_paths
            .contains(&format!("{scope_prefix}counter"))
    );
}

#[test]
fn state_syscall_reads_world_snapshot() {
    crate::test_alias::ensure();
    let mut world = World::new();
    let path: StatePath = "counter".parse().unwrap();
    let value_bytes = u64_state_bytes(1_u64, "encode state value");
    world
        .smart_contract_state
        .insert(path.clone(), value_bytes.clone());
    let (mut host, mut vm) = local_alice_state_host(world, 10_000);

    let path_ptr = store_state_path_tlv(&mut vm, &path);
    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_state_value_gas(&path, value_bytes.len())),
        "STATE_GET should read from the world snapshot"
    );
    let value = decode_u64_state_output(&vm, "snapshot tlv", "decode state value");
    assert_eq!(value, 1);
}

#[test]
fn state_syscall_reads_live_query_state_without_eager_snapshot() {
    crate::test_alias::ensure();
    let mut world = World::new();
    let path: StatePath = "counter".parse().unwrap();
    let value_bytes = u64_state_bytes(7_u64, "encode state value");
    world
        .smart_contract_state
        .insert(path.clone(), value_bytes.clone());
    world.smart_contract_state.insert(
        "unrelated/key".parse().unwrap(),
        u64_state_bytes(9_u64, "encode unrelated value"),
    );
    let state = test_state(world);
    let view = state.view();
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHostImpl::new(authority);
    host.set_local_contract_debug_execution();
    host.set_query_state(&view);
    let mut vm = IVM::new(10_000);

    let path_ptr = store_state_path_tlv(&mut vm, &path);
    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_state_value_gas(&path, value_bytes.len())),
        "STATE_GET should read from live query state without cloning the durable map"
    );
    assert!(
        host.durable_state_base.is_empty(),
        "live contract-call hosts should not eagerly clone smart_contract_state"
    );
    let value = decode_u64_state_output(&vm, "live state tlv", "decode state value");
    assert_eq!(value, 7);

    let prefix: StatePath = "counter".parse().unwrap();
    let prefix_ptr = store_state_path_tlv(&mut vm, &prefix);
    set_state_page_registers(&mut vm, prefix_ptr, 0, ivm_sys::STATE_KEYS_MAX_ITEMS);
    host.syscall(ivm_sys::SYSCALL_STATE_KEYS, &mut vm)
        .expect("STATE_KEYS should read live query-state keys");
    assert_eq!(vm.register(11), 1);
    assert_eq!(vm.register(12), 1);
}

#[test]
fn state_keys_uses_scoped_ordered_range_amid_large_unrelated_state() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let contract = derive_fixture_contract_address(&authority, 0x51a7e).expect("derive contract");
    let context = fixture_contract_context(contract, Some("range::state"), "list");
    let mut scope_host = local_contract_host(authority.clone());
    scope_host.set_contract_runtime_context(Some(context.clone()));

    let expected = ["orders/1", "orders/10", "orders/2"]
        .map(|raw| raw.parse::<StatePath>().expect("state key"))
        .to_vec();
    let collisions = ["orders-shadow/1", "orders0/1"]
        .map(|raw| raw.parse::<StatePath>().expect("text-prefix collision"));
    let mut world = World::new();
    for (index, key) in expected.iter().rev().enumerate() {
        let physical = scope_host
            .scoped_durable_state_path(key)
            .expect("scope key")
            .expect("contract scope");
        world.smart_contract_state.insert(
            physical,
            norito::to_bytes(&u64::try_from(index).expect("small index"))
                .expect("encode state value"),
        );
    }
    for key in collisions {
        let physical = scope_host
            .scoped_durable_state_path(&key)
            .expect("scope collision")
            .expect("contract scope");
        world.smart_contract_state.insert(physical, vec![0x5a; 64]);
    }
    for index in 0..4_096_u32 {
        let side = if index % 2 == 0 { "aa" } else { "zz" };
        let key: StatePath = format!("{side}-global-unrelated/{index:05}")
            .parse()
            .expect("unrelated state key");
        world.smart_contract_state.insert(key, vec![0xa5; 256]);
    }

    let state = test_state(world);
    let view = state.view();
    let mut host = CoreHostImpl::new(authority);
    host.set_local_contract_debug_execution();
    host.set_query_state(&view);
    host.set_contract_runtime_context(Some(context));
    let mut vm = IVM::new(u64::MAX);
    let prefix: StatePath = "orders".parse().expect("state prefix");
    let prefix_ptr = store_state_path_tlv(&mut vm, &prefix);
    let prefix_payload_len = norito_blob(&prefix).len();
    let (_, _, scan_work_gas) = host
        .collect_durable_state_keys(
            &vm,
            &prefix,
            prefix_payload_len,
            0,
            ivm_sys::STATE_KEYS_MAX_ITEMS,
        )
        .expect("measure scoped state-key scan");

    set_state_page_registers(&mut vm, prefix_ptr, 0, ivm_sys::STATE_KEYS_MAX_ITEMS);
    let keys_gas = host
        .syscall(ivm_sys::SYSCALL_STATE_KEYS, &mut vm)
        .expect("STATE_KEYS should use the scoped range");
    assert_eq!(vm.register(11), 3, "only path-prefix keys count");
    assert_eq!(vm.register(12), 3, "all matching keys fit one page");
    let keys_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("state keys TLV");
    let keys: Vec<StatePath> = norito::decode_from_bytes(keys_tlv.payload).expect("decode keys");
    assert_eq!(keys, expected, "keys retain canonical Name/Norito order");
    assert_eq!(
        keys_gas,
        ivm::host::STATE_QUERY_GAS_BASE
            .saturating_add(scan_work_gas)
            .saturating_add(u64::try_from(keys_tlv.payload.len()).expect("payload length")),
        "gas covers matching keys and same-text-prefix candidates, but not global state"
    );

    vm.set_register(10, prefix_ptr);
    let count_gas = host
        .syscall(ivm_sys::SYSCALL_STATE_COUNT, &mut vm)
        .expect("STATE_COUNT should use the same scoped range");
    assert_eq!(vm.register(10), 3);
    assert_eq!(
        count_gas,
        ivm::host::STATE_QUERY_GAS_BASE.saturating_add(scan_work_gas),
        "count gas covers every range candidate examined"
    );

    set_state_page_registers(&mut vm, prefix_ptr, 0, ivm_sys::STATE_KEYS_MAX_ITEMS + 1);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_KEYS, &mut vm),
        Err(ivm::VMError::NoritoInvalid),
        "the deterministic page bound is enforced before state scanning"
    );
}

#[test]
fn state_has_and_len_borrow_values_amid_large_unrelated_state() {
    crate::test_alias::ensure();
    let target: StatePath = "target/large".parse().expect("target state key");
    let target_value = vec![0xc3; 512 * 1024];
    let mut world = World::new();
    world
        .smart_contract_state
        .insert(target.clone(), target_value.clone());
    for index in 0..2_048_u32 {
        let key: StatePath = format!("unrelated/{index:05}")
            .parse()
            .expect("unrelated state key");
        world.smart_contract_state.insert(key, vec![0x3c; 512]);
    }
    let state = test_state(world);
    let view = state.view();
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHostImpl::new(authority);
    host.set_local_contract_debug_execution();
    host.set_query_state(&view);
    let mut vm = IVM::new(u64::MAX);
    let target_ptr = store_state_path_tlv(&mut vm, &target);

    vm.set_register(10, target_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_HAS, &mut vm),
        Ok(test_state_path_gas(&target))
    );
    assert_eq!(vm.register(10), 1);
    assert!(host.durable_state_base.is_empty());

    vm.set_register(10, target_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_LEN, &mut vm),
        Ok(test_state_path_gas(&target))
    );
    assert_eq!(
        vm.register(10),
        u64::try_from(target_value.len()).expect("length fits")
    );
    assert_eq!(vm.register(11), 1);
    assert!(
        host.durable_state_base.is_empty(),
        "metadata-only queries must not materialize a durable-state snapshot"
    );
}

#[test]
fn state_get_preflights_gas_before_world_state_output() {
    crate::test_alias::ensure();
    let mut world = World::new();
    let path: StatePath = "large".parse().expect("state key");
    world
        .smart_contract_state
        .insert(path.clone(), vec![0xabu8; 128]);
    let (mut host, mut vm) = local_alice_state_host(world, u64::MAX);
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let code = [
        ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            ivm_sys::SYSCALL_STATE_GET as u8,
        )
        .to_le_bytes(),
        ivm::encoding::wide::encode_halt().to_le_bytes(),
    ]
    .concat();
    vm.load_program(&build_authenticated_test_contract_program_with_states(
        &code,
        0,
        false,
        vec![ivm::EmbeddedStateDescriptor {
            name: path.to_string(),
            ty: ivm::EmbeddedStateType::Bytes,
        }],
    ))
    .expect("load authenticated state query program");
    vm.set_register(10, path_ptr);
    vm.set_register(11, 0xfeed);
    vm.set_gas_limit(20);

    let error = vm
        .run_with_host(&mut host)
        .expect_err("world-state response cost exceeds the syscall reserve");

    assert_eq!(error, ivm::VMError::OutOfGas);
    assert_eq!(
        vm.remaining_gas(),
        15,
        "an unaffordable reserve must not be partially debited"
    );
    assert_eq!(
        vm.register(10),
        path_ptr,
        "STATE_GET must not allocate output"
    );
    assert_eq!(vm.register(11), 0xfeed, "STATE_GET must not mutate outputs");
}

#[test]
fn state_syscall_reads_world_snapshot_spills_to_heap_when_input_fills() {
    crate::test_alias::ensure();
    let mut world = World::new();
    let path: StatePath = "counter".parse().unwrap();
    let expected = vec![0xA5; 96];
    let value_bytes = norito::to_bytes(&expected).expect("encode state value");
    world.smart_contract_state.insert(path.clone(), value_bytes);
    let (mut host, mut vm) = local_alice_state_host(world, u64::MAX);

    let path_ptr = store_state_path_tlv(&mut vm, &path);
    fill_vm_input(&mut vm);

    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_state_value_gas(
            &path,
            norito::to_bytes(&expected)
                .expect("encode state value")
                .len()
        )),
        "STATE_GET should spill to heap when input space is exhausted"
    );
    let out_ptr = vm.register(10);
    assert!(
        (ivm::Memory::HEAP_START..ivm::Memory::INPUT_START).contains(&out_ptr),
        "contract runtime state_get should return a heap pointer once input is full"
    );
    let tlv = vm.validate_tlv(out_ptr).expect("spilled snapshot tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let value: Vec<u8> = norito::decode_from_bytes(tlv.payload).expect("decode state value");
    assert_eq!(value, expected);
}

#[test]
fn state_syscall_unscoped_overlay_overrides_base_value_without_context() {
    crate::test_alias::ensure();
    let mut world = World::new();
    let path: StatePath = "counter".parse().unwrap();
    world.smart_contract_state.insert(
        path.clone(),
        u64_state_bytes(7_u64, "encode base state value"),
    );
    let (mut host, mut vm) = local_alice_state_host(world, 10_000);

    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let value_ptr = store_u64_state_tlv(&mut vm, 22_u64, "encode overlay state value");

    set_state_write_registers(&mut vm, path_ptr, value_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Ok(test_u64_state_value_gas(
            &path,
            22_u64,
            "encode overlay state value",
        )),
        "STATE_SET should stage an unscoped overlay value without runtime context"
    );

    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_u64_state_value_gas(
            &path,
            22_u64,
            "encode overlay state value",
        )),
        "unscoped overlay should override the persisted base value"
    );
    let value = decode_u64_state_output(&vm, "overlay state tlv", "decode overlay state");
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
    crate::test_alias::ensure();
    let mut world = World::new();
    let path: StatePath = "counter".parse().unwrap();
    world.smart_contract_state.insert(
        path.clone(),
        u64_state_bytes(7_u64, "encode base state value"),
    );
    let (mut host, mut vm) = local_alice_state_host(world, 10_000);

    let path_ptr = store_state_path_tlv(&mut vm, &path);
    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm),
        Ok(test_state_path_gas(&path)),
        "STATE_DEL should stage an unscoped tombstone without runtime context"
    );

    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_state_path_gas(&path)),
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
    crate::test_alias::ensure();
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
        let value_ptr = store_u64_state_tlv(&mut vm, 7_u64, "encode state value");

        set_state_write_registers(&mut vm, path_ptr, value_ptr);
        assert_eq!(
            host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
            Err(ivm::VMError::GenericSyscallNotAllowed {
                syscall: ivm_sys::SYSCALL_STATE_SET,
            }),
            "generic IVM must not write `{prefix}`"
        );
        assert!(host.durable_state_overlay.is_empty());

        vm.set_register(10, path_ptr);
        assert_eq!(
            host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
            Err(ivm::VMError::GenericSyscallNotAllowed {
                syscall: ivm_sys::SYSCALL_STATE_GET,
            }),
            "generic IVM must not read `{prefix}`"
        );
        vm.set_register(10, path_ptr);
        assert_eq!(
            host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm),
            Err(ivm::VMError::GenericSyscallNotAllowed {
                syscall: ivm_sys::SYSCALL_STATE_DEL,
            }),
            "generic IVM must not tombstone `{prefix}`"
        );

        let reserved_prefix: StatePath = prefix.parse().expect("valid reserved state prefix");
        let prefix_ptr = store_state_path_tlv(&mut vm, &reserved_prefix);
        set_state_page_registers(&mut vm, prefix_ptr, 0, ivm_sys::STATE_KEYS_MAX_ITEMS);
        assert_eq!(
            host.syscall(ivm_sys::SYSCALL_STATE_KEYS, &mut vm),
            Err(ivm::VMError::GenericSyscallNotAllowed {
                syscall: ivm_sys::SYSCALL_STATE_KEYS,
            }),
            "generic IVM must not enumerate `{prefix}`"
        );
    }
}

#[test]
fn lifecycle_completion_tombstone_tracks_the_physical_marker_read() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let contract_address =
        derive_fixture_contract_address(&authority, 203).expect("derive contract address");
    let transition = crate::smartcontracts::code::PendingContractLifecycle::Hajimari {
        transition_id: Hash::new(b"lifecycle-host-transition"),
        code_hash: Hash::new(b"lifecycle-code"),
    };
    let marker = crate::smartcontracts::code::contract_lifecycle_state_key(&contract_address);
    let mut host = CoreHost::new(authority).with_access_logging();
    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract_address.clone(),
        None,
        "hajimari",
    )));
    host.set_contract_lifecycle_transition(&contract_address, transition);

    assert_eq!(host.durable_state_overlay.get(&marker), Some(&None));
    assert!(
        host.state_access_log
            .durable_read_paths
            .contains(marker.as_ref()),
        "the scheduler must fingerprint the exact lifecycle marker"
    );
    assert!(
        host.state_access_log
            .read_keys
            .contains(&format!("lifecycle:{contract_address}"))
    );
    assert!(
        host.state_access_log
            .write_keys
            .contains(&format!("lifecycle:{contract_address}"))
    );
}

#[test]
fn state_syscall_reads_scoped_overlay_spills_to_heap_when_input_fills() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut host = local_contract_host(authority.clone());
    let mut vm = IVM::new(10_000);

    let path: StatePath = "counter".parse().unwrap();
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let expected = vec![0x3C; 80];
    let value_ptr = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &norito::to_bytes(&expected).expect("encode state value"),
    );
    let contract = derive_fixture_contract_address(&authority, 44).expect("derive contract");
    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract,
        Some("spill::overlay"),
        "read",
    )));

    set_state_write_registers(&mut vm, path_ptr, value_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Ok(test_state_value_gas(
            &path,
            norito::to_bytes(&expected)
                .expect("encode state value")
                .len()
        ))
    );

    fill_vm_input(&mut vm);

    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_state_value_gas(
            &path,
            norito::to_bytes(&expected)
                .expect("encode state value")
                .len()
        )),
        "scoped overlay STATE_GET should spill to heap when input space is exhausted"
    );
    let out_ptr = vm.register(10);
    assert!(
        (ivm::Memory::HEAP_START..ivm::Memory::INPUT_START).contains(&out_ptr),
        "scoped overlay state_get should return a heap pointer once input is full"
    );
    let tlv = vm.validate_tlv(out_ptr).expect("spilled overlay tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let value: Vec<u8> = norito::decode_from_bytes(tlv.payload).expect("decode state value");
    assert_eq!(value, expected);
}

#[test]
fn state_syscall_ignores_unscoped_value_when_scoped_value_exists() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let path: StatePath = "counter".parse().unwrap();
    let contract = derive_fixture_contract_address(&authority, 46).expect("derive contract");
    let context = fixture_contract_context(contract, Some("scoped::base"), "read");
    let scoped_path = scoped_test_state_path(&authority, &context, &path);

    let mut world = World::new();
    world.smart_contract_state.insert(
        path.clone(),
        u64_state_bytes(7_u64, "encode unscoped state value"),
    );
    world.smart_contract_state.insert(
        scoped_path,
        u64_state_bytes(11_u64, "encode scoped state value"),
    );
    let state = test_state(world);
    let mut host = local_contract_host_from_state(authority, &state);
    host.set_contract_runtime_context(Some(context));

    let mut vm = IVM::new(10_000);
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    fill_vm_input(&mut vm);

    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_u64_state_value_gas(
            &path,
            11_u64,
            "encode scoped state value",
        )),
        "STATE_GET must resolve only the scoped persisted value"
    );
    let out_ptr = vm.register(10);
    assert!(
        (ivm::Memory::HEAP_START..ivm::Memory::INPUT_START).contains(&out_ptr),
        "scoped base STATE_GET should spill to heap once input is exhausted"
    );
    let value = decode_u64_state_output(&vm, "scoped base tlv", "decode scoped state");
    assert_eq!(value, 11);
}

#[test]
fn state_keys_syscall_strips_scope_and_applies_tombstones() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let contract = derive_fixture_contract_address(&authority, 146).expect("derive contract");
    let context = fixture_contract_context(contract, Some("state::keys"), "list");
    let scoped_key: StatePath = "orders/2".parse().unwrap();
    let scoped_path = scoped_test_state_path(&authority, &context, &scoped_key);

    let mut world = World::new();
    world.smart_contract_state.insert(
        "orders/1".parse().unwrap(),
        u64_state_bytes(1_u64, "encode unscoped state value"),
    );
    world.smart_contract_state.insert(
        scoped_path,
        u64_state_bytes(2_u64, "encode scoped state value"),
    );
    world.smart_contract_state.insert(
        "accounts/1".parse().unwrap(),
        u64_state_bytes(3_u64, "encode unrelated state value"),
    );
    let state = test_state(world);
    let mut host = local_contract_host_from_state(authority, &state);
    host.set_contract_runtime_context(Some(context));
    let mut vm = IVM::new(10_000);

    let unscoped_key: StatePath = "orders/1".parse().unwrap();
    let unscoped_ptr = store_state_path_tlv(&mut vm, &unscoped_key);
    vm.set_register(10, unscoped_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm),
        Ok(test_state_path_gas(&unscoped_key))
    );

    let prefix: StatePath = "orders".parse().unwrap();
    let prefix_ptr = store_state_path_tlv(&mut vm, &prefix);
    set_state_page_registers(&mut vm, prefix_ptr, 0, ivm_sys::STATE_KEYS_MAX_ITEMS);
    let gas = host
        .syscall(ivm_sys::SYSCALL_STATE_KEYS, &mut vm)
        .expect("STATE_KEYS should list scoped keys");

    assert!(gas > 0);
    assert_eq!(vm.register(11), 1);
    assert_eq!(vm.register(12), 1);
    let tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("state keys tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let keys: Vec<StatePath> = norito::decode_from_bytes(tlv.payload).expect("decode key list");
    assert_eq!(keys, vec![scoped_key.clone()]);

    let (_, _, count_scan_work_gas) = host
        .collect_durable_state_keys(&vm, &prefix, norito_blob(&prefix).len(), u64::MAX, 0)
        .expect("measure scoped state-count scan");
    vm.set_register(10, prefix_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_COUNT, &mut vm),
        Ok(ivm::host::STATE_QUERY_GAS_BASE.saturating_add(count_scan_work_gas))
    );
    assert_eq!(vm.register(10), 1);

    let scoped_ptr = store_state_path_tlv(&mut vm, &scoped_key);
    vm.set_register(10, scoped_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_HAS, &mut vm),
        Ok(test_state_path_gas(&scoped_key))
    );
    assert_eq!(vm.register(10), 1);

    vm.set_register(10, scoped_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_LEN, &mut vm),
        Ok(test_state_path_gas(&scoped_key))
    );
    assert_eq!(
        vm.register(10),
        u64::try_from(u64_state_bytes(2_u64, "encode scoped state value").len())
            .expect("length fits")
    );
    assert_eq!(vm.register(11), 1);
}

#[test]
fn state_syscall_scoped_overlay_overrides_scoped_base_without_touching_unscoped_state() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let path: StatePath = "counter".parse().unwrap();
    let contract = derive_fixture_contract_address(&authority, 47).expect("derive contract");
    let context = fixture_contract_context(contract, Some("scoped::overlay"), "write");
    let scoped_path = scoped_test_state_path(&authority, &context, &path);

    let mut world = World::new();
    world.smart_contract_state.insert(
        path.clone(),
        u64_state_bytes(7_u64, "encode unscoped state value"),
    );
    world.smart_contract_state.insert(
        scoped_path.clone(),
        u64_state_bytes(11_u64, "encode scoped state value"),
    );
    let state = test_state(world);
    let mut host = local_contract_host_from_state(authority, &state);
    host.set_contract_runtime_context(Some(context));

    let mut vm = IVM::new(10_000);
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let value_ptr = store_u64_state_tlv(&mut vm, 22_u64, "encode overlay state value");

    set_state_write_registers(&mut vm, path_ptr, value_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Ok(test_u64_state_value_gas(
            &path,
            22_u64,
            "encode overlay state value",
        ))
    );

    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_u64_state_value_gas(
            &path,
            22_u64,
            "encode overlay state value",
        )),
        "scoped overlay should win over scoped persisted state"
    );
    let value = decode_u64_state_output(&vm, "overlay state tlv", "decode overlay state");
    assert_eq!(value, 22);

    let overlay = host.drain_durable_state_overlay();
    assert!(
        !overlay.contains_key(&path),
        "scoped overlay should not write through the unscoped path"
    );
    let stored = overlay
        .get(&scoped_path)
        .and_then(Option::as_ref)
        .expect("scoped overlay entry");
    let stored_value: u64 =
        norito::decode_from_bytes(stored).expect("decode raw persisted overlay state");
    assert_eq!(stored_value, 22);
}

#[test]
fn state_syscall_scoped_delete_never_tombstones_unscoped_state() {
    crate::test_alias::ensure();
    let path: StatePath = "counter".parse().unwrap();
    let authority: AccountId = fixture_account("alice");
    let contract = derive_fixture_contract_address(&authority, 45).expect("derive contract");
    let context = fixture_contract_context(contract, Some("scope::delete"), "write");
    let scoped_path = scoped_test_state_path(&authority, &context, &path);

    let mut world = World::new();
    world.smart_contract_state.insert(
        path.clone(),
        u64_state_bytes(7_u64, "encode unscoped sentinel"),
    );
    world.smart_contract_state.insert(
        scoped_path.clone(),
        u64_state_bytes(9_u64, "encode scoped state value"),
    );
    let state = test_state(world);
    let mut host = local_contract_host_from_state(authority, &state);
    host.set_contract_runtime_context(Some(context));

    let mut vm = IVM::new(10_000);
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_DEL, &mut vm),
        Ok(test_state_path_gas(&path))
    );

    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_state_path_gas(&path)),
        "scoped tombstone should hide the scoped base value"
    );
    assert_eq!(vm.register(10), 0);

    let overlay = host.drain_durable_state_overlay();
    assert_eq!(overlay.get(&scoped_path), Some(&None));
    assert!(
        !overlay.contains_key(&path),
        "scoped deletion must not mutate the raw namespace"
    );
}

#[test]
fn state_syscall_isolates_paths_by_contract_runtime_context() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut host = local_contract_host(authority.clone());
    let mut vm = IVM::new(10_000);

    let path: StatePath = "counter".parse().unwrap();
    let path_ptr = store_state_path_tlv(&mut vm, &path);

    let contract_a = derive_fixture_contract_address(&authority, 41).expect("derive contract A");
    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract_a.clone(),
        Some("fixture::shared"),
        "write",
    )));
    let value_a_ptr = store_u64_state_tlv(&mut vm, 11_u64, "encode state value A");
    set_state_write_registers(&mut vm, path_ptr, value_a_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Ok(test_u64_state_value_gas(
            &path,
            11_u64,
            "encode state value A",
        ))
    );

    let contract_b = derive_fixture_contract_address(&authority, 42).expect("derive contract B");
    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract_b.clone(),
        Some("fixture::shared"),
        "write",
    )));
    let value_b_ptr = store_u64_state_tlv(&mut vm, 22_u64, "encode state value B");
    set_state_write_registers(&mut vm, path_ptr, value_b_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Ok(test_u64_state_value_gas(
            &path,
            22_u64,
            "encode state value B",
        ))
    );

    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract_a,
        Some("fixture::shared"),
        "read",
    )));
    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_u64_state_value_gas(
            &path,
            11_u64,
            "encode state value A",
        ))
    );
    let value_a_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("state get tlv A");
    let value_a: u64 =
        norito::decode_from_bytes(value_a_tlv.payload).expect("decode state value A");
    assert_eq!(value_a, 11);

    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract_b,
        Some("fixture::shared"),
        "read",
    )));
    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_u64_state_value_gas(
            &path,
            22_u64,
            "encode state value B",
        ))
    );
    let value_b_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("state get tlv B");
    let value_b: u64 =
        norito::decode_from_bytes(value_b_tlv.payload).expect("decode state value B");
    assert_eq!(value_b, 22);
}

#[test]
fn state_syscall_does_not_read_unscoped_key_when_scoped_key_is_missing() {
    crate::test_alias::ensure();
    let mut world = World::new();
    let path: StatePath = "counter".parse().unwrap();
    let value_bytes = u64_state_bytes(7_u64, "encode unscoped sentinel");
    world
        .smart_contract_state
        .insert(path.clone(), value_bytes.clone());
    let state = test_state(world);
    let authority: AccountId = fixture_account("alice");
    let mut host = local_contract_host_from_state(authority.clone(), &state);
    let contract = derive_fixture_contract_address(&authority, 43).expect("derive contract");
    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract,
        Some("scope::reader"),
        "read",
    )));
    let mut vm = IVM::new(10_000);
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    vm.set_register(10, path_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm),
        Ok(test_state_path_gas(&path))
    );
    assert_eq!(
        vm.register(10),
        0,
        "an unscoped value must never cross into a deployed contract namespace"
    );
}

#[test]
fn vrf_epoch_seed_syscall_reads_world_snapshot() {
    crate::test_alias::ensure();
    let mut world = World::new();
    world.vrf_epochs.insert(
        7,
        iroha_data_model::consensus::VrfEpochRecord {
            epoch: 7,
            seed: [0x11; 32],
            epoch_length: 5,
            commit_deadline_offset: 1,
            reveal_deadline_offset: 2,
            roster_len: 0,
            finalized: true,
            updated_at_height: 100,
            participants: Vec::new(),
            late_reveals: Vec::new(),
            committed_no_reveal: Vec::new(),
            no_participation: Vec::new(),
            penalties_applied: false,
            penalties_applied_at_height: None,
            validator_election: None,
        },
    );
    world.vrf_epochs.insert(
        9,
        iroha_data_model::consensus::VrfEpochRecord {
            epoch: 9,
            seed: [0x22; 32],
            epoch_length: 5,
            commit_deadline_offset: 1,
            reveal_deadline_offset: 2,
            roster_len: 0,
            finalized: true,
            updated_at_height: 110,
            participants: Vec::new(),
            late_reveals: Vec::new(),
            committed_no_reveal: Vec::new(),
            no_participation: Vec::new(),
            penalties_applied: false,
            penalties_applied_at_height: None,
            validator_election: None,
        },
    );
    let state = test_state(world);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::from_state(authority, &state).expect("canonical state snapshots");
    let mut vm = IVM::new(10_000);

    let req = ivm::vrf::VrfEpochSeedRequest {
        epoch: 7,
        fallback_to_latest: false,
    };
    let req_bytes = norito_blob(&req);
    let req_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &req_bytes);
    vm.set_register(10, req_ptr);
    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, &vm)
        .expect("quote vrf epoch seed");
    let gas = host
        .syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, &mut vm)
        .expect("vrf epoch seed");
    assert_eq!(vm.register(11), 0);
    let out_ptr = vm.register(10);
    let tlv = vm.memory.validate_tlv(out_ptr).expect("output tlv");
    assert_eq!(
        gas,
        CoreHost::state_query_gas(req_bytes.len().saturating_add(tlv.payload.len()))
    );
    assert_eq!(quote, vm.remaining_gas());
    assert!(gas <= quote);
    let resp: ivm::vrf::VrfEpochSeedResponse =
        norito::decode_from_bytes(tlv.payload).expect("decode response");
    assert!(resp.found);
    assert_eq!(resp.epoch, 7);
    assert_eq!(resp.seed, [0x11; 32]);

    let fallback_req = ivm::vrf::VrfEpochSeedRequest {
        epoch: 99,
        fallback_to_latest: true,
    };
    let fallback_bytes = norito_blob(&fallback_req);
    let fallback_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &fallback_bytes);
    vm.set_register(10, fallback_ptr);
    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, &vm)
        .expect("quote vrf epoch seed fallback");
    let gas = host
        .syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, &mut vm)
        .expect("vrf epoch seed fallback");
    assert_eq!(vm.register(11), 0);
    let out_ptr = vm.register(10);
    let tlv = vm
        .memory
        .validate_tlv(out_ptr)
        .expect("fallback output tlv");
    assert_eq!(
        gas,
        CoreHost::state_query_gas(fallback_bytes.len().saturating_add(tlv.payload.len()))
    );
    assert_eq!(quote, vm.remaining_gas());
    assert!(gas <= quote);
    let resp: ivm::vrf::VrfEpochSeedResponse =
        norito::decode_from_bytes(tlv.payload).expect("decode fallback response");
    assert!(resp.found);
    assert_eq!(resp.epoch, 9);
    assert_eq!(resp.seed, [0x22; 32]);
}

#[test]
fn vrf_epoch_seed_syscall_reports_missing_without_fallback() {
    crate::test_alias::ensure();
    let world = World::new();
    let state = test_state(world);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::from_state(authority, &state).expect("canonical state snapshots");
    let mut vm = IVM::new(10_000);

    let req = ivm::vrf::VrfEpochSeedRequest {
        epoch: 42,
        fallback_to_latest: false,
    };
    let req_bytes = norito_blob(&req);
    let req_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &req_bytes);
    vm.set_register(10, req_ptr);
    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, &vm)
        .expect("quote missing vrf epoch seed");
    let gas = host
        .syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, &mut vm)
        .expect("vrf epoch seed missing");
    assert_eq!(vm.register(11), 0);
    let out_ptr = vm.register(10);
    let tlv = vm.memory.validate_tlv(out_ptr).expect("output tlv");
    assert_eq!(
        gas,
        CoreHost::state_query_gas(req_bytes.len().saturating_add(tlv.payload.len()))
    );
    assert_eq!(quote, vm.remaining_gas());
    assert!(gas <= quote);
    let resp: ivm::vrf::VrfEpochSeedResponse =
        norito::decode_from_bytes(tlv.payload).expect("decode response");
    assert!(!resp.found);
    assert_eq!(resp.epoch, 42);
    assert_eq!(resp.seed, [0u8; 32]);
}

#[test]
fn vrf_epoch_seed_quote_matches_malformed_and_wrong_type_error_responses() {
    crate::test_alias::ensure();
    let host = CoreHost::new(fixture_account("alice"));

    for (pointer_type, payload) in [
        (PointerType::Blob, vec![0x01, 0x02, 0x03]),
        (PointerType::NoritoBytes, vec![0xff, 0x80, 0x00]),
    ] {
        let mut vm = IVM::new(10_000);
        let pointer = store_tlv(&mut vm, pointer_type, &payload);
        vm.set_register(10, pointer);
        let quote = host
            .prepare_syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, &vm)
            .expect("quote malformed VRF request");
        let mut execution_host = CoreHost::new(fixture_account("alice"));
        let actual = execution_host
            .syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, &mut vm)
            .expect("malformed VRF requests return an error response");
        assert_eq!(actual, CoreHost::state_query_gas(payload.len()));
        assert_eq!(quote, vm.remaining_gas());
        assert!(actual <= quote);
        assert_eq!(vm.register(10), 0);
        assert_ne!(vm.register(11), 0);
    }
}

#[test]
fn zk_vote_tally_syscall_reads_world_snapshot() {
    crate::test_alias::ensure();
    let mut world = World::new();
    let mut election = ElectionState::default();
    election.options = 3;
    election.finalized = true;
    election.tally = vec![2, 1, 0];
    world.elections.insert("election-1".to_string(), election);

    let backend = "halo2/ipa";
    let circuit_id = "halo2/ipa:vote-tally";
    let vk_bytes = minimal_zk1_vk_bytes(6);
    let commitment = CoreHost::hash_vk_bytes(backend, &vk_bytes);
    let schema_hash = [5u8; 32];
    let rec = active_vk_record(
        commitment,
        schema_hash,
        backend,
        circuit_id,
        "transfer",
        vk_bytes,
    );
    let vk_id = VerifyingKeyId::new(backend, "vk");
    world.verifying_keys.insert(vk_id.clone(), rec);

    let state = test_state(world);
    let view = state.view();
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority);
    host.set_zk_config(&view.zk);
    host.set_chain_id(&view.chain_id);
    host.set_zk_snapshots_from_world(view.world(), &view.zk)
        .expect("hydrate zk snapshots");
    assert!(host.verifying_keys.contains_key(&vk_id));

    let mut vm = IVM::new(10_000);
    let req = ivm::zk_verify::VoteGetTallyRequest {
        election_id: "election-1".to_string(),
    };
    let req_bytes = norito::to_bytes(&req).expect("encode request");
    let req_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &req_bytes);
    vm.set_register(10, req_ptr);
    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_ZK_VOTE_GET_TALLY, &vm)
        .expect("quote vote tally");
    let gas = host
        .syscall(ivm_sys::SYSCALL_ZK_VOTE_GET_TALLY, &mut vm)
        .expect("vote tally");
    let out_ptr = vm.register(10);
    let tlv = vm.memory.validate_tlv(out_ptr).expect("output tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    assert_eq!(
        gas,
        CoreHost::state_query_gas(req_bytes.len().saturating_add(tlv.payload.len()))
    );
    assert_eq!(quote, vm.remaining_gas());
    assert!(gas <= quote);
    let resp: ivm::zk_verify::VoteGetTallyResponse =
        norito::decode_from_bytes(tlv.payload).expect("decode response");
    assert!(resp.finalized);
    assert_eq!(resp.tally, vec![2, 1, 0]);
}

#[test]
fn zk_election_snapshot_rejects_invalid_shapes_without_replacement() {
    crate::test_alias::ensure();
    let mut host = CoreHost::new(fixture_account("alice"));
    let mut valid = BTreeMap::new();
    valid.insert("valid".to_string(), (1, false, vec![0]));
    host.set_zk_elections_snapshot(valid)
        .expect("one-option election is valid");

    for (id, options, tally) in [
        ("zero-options", 0, Vec::new()),
        ("zero-tally", 64, Vec::new()),
        ("long-tally", 64, vec![0; 65]),
        ("oversized", 65, vec![0; 65]),
    ] {
        let mut invalid = BTreeMap::new();
        invalid.insert(id.to_string(), (options, false, tally));
        assert_eq!(
            host.set_zk_elections_snapshot(invalid),
            Err(ivm::VMError::NoritoInvalid)
        );
        assert!(
            host.zk_elections.contains_key("valid"),
            "failed replacement must preserve the prior snapshot"
        );
    }

    let mut maximum = BTreeMap::new();
    maximum.insert("maximum".to_string(), (64, true, vec![1; 64]));
    host.set_zk_elections_snapshot(maximum)
        .expect("64-option election is valid");
    let response = host
        .vote_get_tally_response(&ivm::zk_verify::VoteGetTallyRequest {
            election_id: "maximum".to_string(),
        })
        .expect("bounded response");
    assert!(response.finalized);
    assert_eq!(response.tally.len(), 64);

    for (id, options, tally) in [
        ("response-zero-options", 0, Vec::new()),
        ("response-zero-tally", 64, Vec::new()),
        ("response-long-tally", 64, vec![0; 65]),
        ("response-oversized", 65, vec![0; 65]),
    ] {
        let tally_len = tally.len();
        host.zk_elections
            .insert(id.to_string(), (options, false, tally));
        assert_eq!(
            host.vote_get_tally_response(&ivm::zk_verify::VoteGetTallyRequest {
                election_id: id.to_string(),
            }),
            Err(ivm::VMError::NoritoInvalid)
        );
        assert_eq!(
            host.zk_elections
                .get(id)
                .expect("corrupt fixture remains intact")
                .2
                .len(),
            tally_len,
            "response rejection must not truncate the stored tally"
        );
    }
}

#[test]
fn zk_snapshot_hydration_enforces_v1_election_boundaries() {
    crate::test_alias::ensure();
    for (options, tally_len, valid) in [
        (0, 0, false),
        (64, 0, false),
        (64, 64, true),
        (64, 65, false),
        (65, 65, false),
    ] {
        let mut world = World::new();
        let election = ElectionState {
            options,
            tally: vec![0; tally_len],
            ..ElectionState::default()
        };
        world.elections.insert("candidate".to_string(), election);

        let state = test_state(world);
        let view = state.view();
        let mut host = CoreHost::new(fixture_account("alice"));
        let mut prior = BTreeMap::new();
        prior.insert("prior".to_string(), (1, true, vec![9]));
        host.set_zk_elections_snapshot(prior)
            .expect("seed prior snapshot");

        let result = host.set_zk_snapshots_from_world(view.world(), &view.zk);
        if valid {
            result.expect("64-option, 64-counter snapshot is valid");
            assert_eq!(
                host.zk_elections.get("candidate").cloned(),
                Some((64, false, vec![0; 64]))
            );
            assert!(!host.zk_elections.contains_key("prior"));
        } else {
            assert_eq!(result, Err(ivm::VMError::NoritoInvalid));
            assert_eq!(
                host.zk_elections.get("prior").cloned(),
                Some((1, true, vec![9]))
            );
            assert!(!host.zk_elections.contains_key("candidate"));
        }
    }
}

#[test]
fn from_state_hydrates_zk_snapshots() {
    crate::test_alias::ensure();
    let mut world = World::new();
    let mut parameters = world.parameters.block();
    parameters.get_mut().smart_contract.max_output_items =
        NonZeroU64::new(23).expect("non-zero item limit");
    parameters.get_mut().smart_contract.max_output_bytes =
        NonZeroU64::new(65_536).expect("non-zero byte limit");
    parameters.commit();

    let asset_def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("zkd", "universal").unwrap(),
        "zcoin".parse().unwrap(),
    );
    let mut zk_state = ZkAssetState::default();
    zk_state.root_history = vec![[1u8; 32], [2u8; 32]];
    world.zk_assets.insert(asset_def_id.clone(), zk_state);

    let mut election = ElectionState::default();
    election.options = 2;
    election.finalized = true;
    election.tally = vec![1, 2];
    world.elections.insert("election-1".to_string(), election);

    let backend = "halo2/ipa";
    let circuit_id = "halo2/ipa:state-hydrate";
    let vk_bytes = minimal_zk1_vk_bytes(6);
    let commitment = CoreHost::hash_vk_bytes(backend, &vk_bytes);
    let schema_hash = [7u8; 32];
    let rec = active_vk_record(
        commitment,
        schema_hash,
        backend,
        circuit_id,
        "transfer",
        vk_bytes,
    );
    let vk_id = VerifyingKeyId::new(backend, "vk");
    world.verifying_keys.insert(vk_id.clone(), rec);

    let state = test_state(world);
    let expected_zk_gas_schedule = {
        let view = state.view();
        ivm::gas::ZkGasScheduleV1::from_rates(
            view.zk.gas.proof_base,
            view.zk.gas.per_public_input,
            view.zk.gas.per_proof_byte,
        )
    };
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::from_state(authority, &state).expect("canonical state snapshots");

    assert_eq!(
        host.instruction_queue_limits,
        HostOutputLimits::new(23, 65_536)
    );
    assert_eq!(host.zk_gas_schedule(), expected_zk_gas_schedule);
    assert_eq!(host.default.zk_gas_schedule(), expected_zk_gas_schedule);
    let halo2 = state.view().zk.halo2.clone();
    host.set_halo2_config(&halo2);
    assert_eq!(host.zk_gas_schedule(), expected_zk_gas_schedule);
    assert_eq!(host.default.zk_gas_schedule(), expected_zk_gas_schedule);

    assert_eq!(
        host.zk_roots
            .get(&asset_def_id)
            .cloned()
            .unwrap_or_default(),
        vec![[1u8; 32], [2u8; 32]]
    );
    let (options, finalized, tally) =
        host.zk_elections
            .get("election-1")
            .cloned()
            .unwrap_or((0, false, Vec::new()));
    assert_eq!(options, 2);
    assert!(finalized);
    assert_eq!(tally, vec![1, 2]);
    assert!(host.verifying_keys.contains_key(&vk_id));

    let mut vm = IVM::new(10_000);
    let req = ivm::zk_verify::RootsGetRequest {
        asset_id: asset_def_id.to_string(),
        max: 2,
    };
    let req_bytes = norito::to_bytes(&req).expect("encode request");
    let req_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &req_bytes);
    vm.set_register(10, req_ptr);
    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_ZK_ROOTS_GET, &vm)
        .expect("quote roots get");
    let gas = host
        .syscall(ivm_sys::SYSCALL_ZK_ROOTS_GET, &mut vm)
        .expect("roots get");
    let out_ptr = vm.register(10);
    let tlv = vm.memory.validate_tlv(out_ptr).expect("roots output tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    assert_eq!(
        gas,
        CoreHost::state_query_gas(req_bytes.len().saturating_add(tlv.payload.len()))
    );
    assert_eq!(quote, vm.remaining_gas());
    assert!(gas <= quote);
    let resp: ivm::zk_verify::RootsGetResponse =
        norito::decode_from_bytes(tlv.payload).expect("decode roots response");
    assert_eq!(resp.latest, [2u8; 32]);
    assert_eq!(resp.roots, vec![[1u8; 32], [2u8; 32]]);
    assert_eq!(resp.height, 2);
}

#[test]
fn zk_roots_prepare_reserves_gas_at_history_cap_and_maximal_request() {
    crate::test_alias::ensure();
    let authority = fixture_account("alice");
    let asset = AssetDefinitionId::new(
        DomainId::try_new("zkquote", "universal").expect("domain"),
        "asset".parse().expect("asset name"),
    );
    let mut host = CoreHost::new(authority);
    host.zk_root_history_cap = 256;
    host.zk_roots.insert(
        asset.clone(),
        (0..384_u16)
            .map(|index| {
                let mut root = [0_u8; 32];
                root[..2].copy_from_slice(&index.to_le_bytes());
                root
            })
            .collect(),
    );
    let request = ivm::zk_verify::RootsGetRequest {
        asset_id: asset.to_string(),
        max: u32::MAX,
    };
    let request_payload = norito::to_bytes(&request).expect("encode roots request");
    let mut vm = IVM::new(1_000_000);
    let request_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &request_payload);
    vm.set_register(10, request_ptr);

    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_ZK_ROOTS_GET, &vm)
        .expect("quote maximal roots request");
    let actual = host
        .syscall(ivm_sys::SYSCALL_ZK_ROOTS_GET, &mut vm)
        .expect("execute maximal roots request");
    assert_eq!(quote, vm.remaining_gas());
    assert!(actual <= quote);
    let response_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("roots response TLV");
    let response: ivm::zk_verify::RootsGetResponse =
        norito::decode_from_bytes(response_tlv.payload).expect("decode roots response");
    assert_eq!(response.height, 384);
    assert_eq!(response.roots.len(), 256);
    assert_eq!(
        response.latest,
        *host.zk_roots[&asset].last().expect("latest root")
    );
}

#[test]
fn state_syscall_flushes_to_wsv() {
    crate::test_alias::ensure();
    let world = World::new();
    let state = test_state(world);
    let authority: AccountId = fixture_account("alice");
    let header = iroha_data_model::block::BlockHeader::new(
        nonzero_ext::nonzero!(1_u64),
        None,
        None,
        None,
        0,
        0,
    );
    let mut block = state.block(header);
    let mut stx = block.transaction();
    let mut host = local_contract_host(authority);
    host.set_durable_state_snapshot_from_world(&stx.world);

    let mut vm = IVM::new(10_000);
    let path: StatePath = "counter".parse().unwrap();
    let path_ptr = store_state_path_tlv(&mut vm, &path);
    let value_bytes = u64_state_bytes(1_u64, "encode state value");
    let value_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &value_bytes);
    set_state_write_registers(&mut vm, path_ptr, value_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_STATE_SET, &mut vm),
        Ok(test_state_value_gas(&path, value_bytes.len())),
        "STATE_SET should stage the overlay"
    );

    // Exercise the durable-state flush primitive directly. Local-debug
    // artifacts are intentionally rejected by the public apply path.
    host.flush_durable_state(&mut stx)
        .expect("flush overlay into transaction");
    let stored = stx
        .world
        .smart_contract_state
        .get(&path)
        .expect("stored value");
    let value: u64 = norito::decode_from_bytes(stored).expect("decode raw persisted state value");
    assert_eq!(value, 1);
}

fn dummy_env(
    circuit_id: &str,
    vk_hash: [u8; 32],
    public_inputs: Vec<u8>,
    proof_bytes: Vec<u8>,
) -> Vec<u8> {
    let env = iroha_data_model::zk::OpenVerifyEnvelope {
        backend: BackendTag::Halo2IpaPasta,
        circuit_id: circuit_id.to_string(),
        vk_hash,
        public_inputs,
        proof_bytes,
        aux: Vec::new(),
    };
    norito::to_bytes(&env).expect("serialize envelope")
}

fn mutated_dummy_env(
    circuit_id: &str,
    vk_hash: [u8; 32],
    public_inputs: Vec<u8>,
    proof_bytes: Vec<u8>,
    mutate: impl FnOnce(&mut iroha_data_model::zk::OpenVerifyEnvelope),
) -> Vec<u8> {
    let mut env: iroha_data_model::zk::OpenVerifyEnvelope =
        ivm::host::decode_canonical_zk_envelope(&dummy_env(
            circuit_id,
            vk_hash,
            public_inputs,
            proof_bytes,
        ))
        .expect("decode dummy envelope");
    mutate(&mut env);
    norito::to_bytes(&env).expect("serialize mutated envelope")
}

fn minimal_zk1_vk_bytes(k: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"ZK1\0");
    bytes.extend_from_slice(b"IPAK");
    bytes.extend_from_slice(&(4u32).to_le_bytes());
    bytes.extend_from_slice(&k.to_le_bytes());
    bytes
}

fn schema_hash(public_inputs: &[u8]) -> [u8; 32] {
    Hash::new(public_inputs).into()
}

fn active_vk_record(
    commitment: [u8; 32],
    schema_hash: [u8; 32],
    backend: &str,
    circuit_id: &str,
    namespace: &str,
    vk_bytes: Vec<u8>,
) -> VerifyingKeyRecord {
    let (backend_tag, curve) = if crate::zk::is_stark_fri_v1_backend(backend) {
        (BackendTag::Stark, "goldilocks")
    } else {
        (BackendTag::Halo2IpaPasta, "pallas")
    };
    let mut rec = VerifyingKeyRecord::new_with_owner(
        1,
        circuit_id.to_string(),
        None,
        namespace,
        backend_tag,
        curve,
        schema_hash,
        commitment,
    );
    rec.status = iroha_data_model::confidential::ConfidentialStatus::Active;
    rec.max_proof_bytes = 1024 * 1024;
    rec.gas_schedule_id = Some(
        if crate::zk::is_stark_fri_v1_backend(backend) {
            "stark_default"
        } else {
            "halo2_default"
        }
        .to_owned(),
    );
    rec.key = Some(VerifyingKeyBox::new(backend.into(), vk_bytes));
    rec
}

const DUMMY_ZK_BACKEND: &str = "halo2/ipa";
const DUMMY_ZK_CIRCUIT_ID: &str = "halo2/ipa:transfer-check";

fn dummy_zk_registry_host(
    namespace: &str,
    public_inputs: Vec<u8>,
) -> (CoreHost, Vec<u8>, [u8; 32], [u8; 32]) {
    crate::test_alias::ensure();
    let mut host = CoreHost::new(fixture_account("alice"));
    host.set_chain_id_bytes(b"chain".to_vec());
    host.set_current_manifest_id(Some("core".to_owned()));
    let vk_bytes = minimal_zk1_vk_bytes(6);
    let commitment = CoreHost::hash_vk_bytes(DUMMY_ZK_BACKEND, &vk_bytes);
    let schema_hash = schema_hash(&public_inputs);
    let record = active_vk_record(
        commitment,
        schema_hash,
        DUMMY_ZK_BACKEND,
        DUMMY_ZK_CIRCUIT_ID,
        namespace,
        vk_bytes.clone(),
    );
    host.set_verifying_keys(BTreeMap::from([(
        VerifyingKeyId::new(DUMMY_ZK_BACKEND, "vk"),
        record,
    )]))
    .expect("set registry");
    (host, vk_bytes, commitment, schema_hash)
}

#[cfg(feature = "zk-halo2-ipa")]
fn enable_halo2_batch_verifier(host: &mut CoreHost, verifier_max_batch: u32, max_k: u32) {
    let cfg = ivm::host::ZkHalo2Config {
        enabled: true,
        curve: ivm::host::ZkCurve::Pallas,
        backend: ivm::host::ZkHalo2Backend::Ipa,
        max_k,
        verifier_budget_ms: 200,
        verifier_max_batch,
        max_proof_bytes: usize::MAX,
        ..ivm::host::ZkHalo2Config::default()
    };
    host.halo2_config = cfg;
    host.default.set_zk_halo2_config(cfg);
}

#[cfg(feature = "zk-halo2-ipa")]
fn registered_halo2_batch_fixture(
    host: &mut CoreHost,
    circuit_id: &str,
    namespace: &str,
) -> iroha_data_model::zk::OpenVerifyEnvelope {
    let backend = "halo2/ipa";
    let fixture_seed = crate::zk::test_utils::halo2_fixture_envelope(circuit_id, [0u8; 32]);
    let vk_bytes = fixture_seed.vk_bytes.expect("fixture vk bytes");
    let commitment = CoreHost::hash_vk_bytes(backend, &vk_bytes);
    let fixture = crate::zk::test_utils::halo2_fixture_envelope(circuit_id, commitment);
    let rec = active_vk_record(
        commitment,
        fixture.schema_hash,
        backend,
        circuit_id,
        namespace,
        vk_bytes,
    );
    let mut map = BTreeMap::new();
    map.insert(VerifyingKeyId::new(backend, "vk"), rec);
    host.set_verifying_keys(map).expect("set registry");
    ivm::host::decode_canonical_zk_envelope(&fixture.proof_bytes).expect("decode fixture envelope")
}

#[test]
fn enforce_zk_envelope_maps_errors_and_ok() {
    let public_inputs = vec![1u8, 2, 3, 4];
    let (host, _, commitment, _) = dummy_zk_registry_host("transfer", public_inputs.clone());

    let ok_env = dummy_env(
        DUMMY_ZK_CIRCUIT_ID,
        commitment,
        public_inputs.clone(),
        vec![0xAA; 16],
    );
    assert!(host.enforce_zk_envelope(&ok_env, "transfer").is_ok());

    let bad_circuit_env = dummy_env(
        "halo2/ipa:wrong-circuit",
        commitment,
        public_inputs,
        vec![0xAA; 16],
    );
    assert_eq!(
        host.enforce_zk_envelope(&bad_circuit_env, "transfer"),
        Err(ivm::host::ERR_VK_MISMATCH)
    );
}

#[test]
fn enforce_zk_envelope_rejects_shared_open_verify_shape_failures() {
    let public_inputs = vec![1u8, 2, 3, 4];
    let (mut host, _, commitment, _) = dummy_zk_registry_host("transfer", public_inputs.clone());
    let circuit_id = DUMMY_ZK_CIRCUIT_ID;
    host.halo2_config.max_envelope_bytes = usize::MAX;
    host.halo2_config.max_proof_bytes = usize::MAX;

    let invalid_cases: [(&str, fn(&mut iroha_data_model::zk::OpenVerifyEnvelope), u64); 10] = [
        (
            "empty circuit id",
            |env| env.circuit_id.clear(),
            ivm::host::ERR_DECODE,
        ),
        (
            "malformed circuit id",
            |env| env.circuit_id = "halo2/ipa:transfer-check\nforged".to_owned(),
            ivm::host::ERR_DECODE,
        ),
        (
            "oversized circuit id",
            |env| {
                env.circuit_id =
                    "a".repeat(iroha_data_model::zk::OPEN_VERIFY_DEFAULT_MAX_CIRCUIT_ID_BYTES + 1);
            },
            ivm::host::ERR_ENVELOPE_SIZE,
        ),
        (
            "zero verifier-key hash",
            |env| env.vk_hash = [0u8; 32],
            ivm::host::ERR_VK_MISSING,
        ),
        (
            "empty public inputs",
            |env| env.public_inputs.clear(),
            ivm::host::ERR_DECODE,
        ),
        (
            "all-zero public inputs",
            |env| env.public_inputs = vec![0u8; 16],
            ivm::host::ERR_DECODE,
        ),
        (
            "oversized public inputs",
            |env| {
                env.public_inputs = vec![
                    0xA5;
                    iroha_data_model::zk::OPEN_VERIFY_DEFAULT_MAX_PUBLIC_INPUT_BYTES
                        + 1
                ];
            },
            ivm::host::ERR_ENVELOPE_SIZE,
        ),
        (
            "empty proof bytes",
            |env| env.proof_bytes.clear(),
            ivm::host::ERR_DECODE,
        ),
        (
            "all-zero proof bytes",
            |env| env.proof_bytes = vec![0u8; 16],
            ivm::host::ERR_DECODE,
        ),
        (
            "auxiliary bytes",
            |env| env.aux = b"ignored-hint".to_vec(),
            ivm::host::ERR_VK_MISMATCH,
        ),
    ];
    for (label, mutate, expected_code) in invalid_cases {
        let payload = mutated_dummy_env(
            circuit_id,
            commitment,
            public_inputs.clone(),
            vec![0xAA; 16],
            mutate,
        );
        assert_eq!(
            host.enforce_zk_envelope(&payload, "transfer"),
            Err(expected_code),
            "{label} should map to the shared validation error code"
        );
    }

    host.halo2_config.max_proof_bytes = 8;
    let too_large_proof = dummy_env(
        circuit_id,
        commitment,
        public_inputs,
        vec![0xAA; host.halo2_config.max_proof_bytes + 1],
    );
    assert_eq!(
        host.enforce_zk_envelope(&too_large_proof, "transfer"),
        Err(ivm::host::ERR_PROOF_LEN)
    );
}
