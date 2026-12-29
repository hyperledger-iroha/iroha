fn contract_caller_test_fixture() -> (AccountId, State, ContractAddress) {
    crate::test_alias::ensure();
    let authority = fixture_account("alice");
    let state = contract_test_state(&authority);
    let caller_contract = install_contract(
        &state,
        &authority,
        r#"
seiyaku Caller {
  view fn main() -> int { return 0; }
}
"#,
        0,
    );
    (authority, state, caller_contract)
}

#[test]
fn call_contract_syscall_returns_schema_bound_typed_norito_record() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_cf575194.ko"),
        1,
    );
    let callee_artifact_bytes = {
        let view = state.view();
        let code_hash = *view
            .world()
            .contract_instances()
            .get(&callee_contract)
            .expect("installed callee contract binding");
        view.world()
            .contract_code()
            .get(&code_hash)
            .expect("installed callee contract artifact")
            .len()
    };

    let (result, vm, durable_state_overlay) = call_contract_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "value",
        Json::new(()),
    );
    let gas = result.expect("call_contract syscall should succeed");
    assert!(gas > 0);
    assert!(durable_state_overlay.is_empty());
    let tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("returned NoritoBytes tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let request_bytes = callee_contract.as_ref().as_bytes().len() + "value".len();
    let return_boundary_bytes = tlv.payload.len().saturating_add(
        iroha_data_model::smart_contract::entrypoint::ENTRYPOINT_RETURN_TLV_ENVELOPE_BYTES_V1,
    );
    let expected_gas = CoreHost::nested_contract_host_gas(
        request_bytes,
        callee_artifact_bytes,
        return_boundary_bytes,
    );
    assert_eq!(gas, expected_gas);
    let schema =
        exact_return_type(iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::Int);
    let record = crate::smartcontracts::ivm::return_value::decode_entrypoint_return_record(
        &schema,
        tlv.payload,
    )
    .expect("decode typed return record");
    let schema_bytes = norito::to_bytes(&schema).expect("encode return schema");
    assert_eq!(
        record.schema_hash,
        iroha_data_model::smart_contract::entrypoint::entrypoint_return_schema_hash_v1(
            &schema_bytes
        )
    );
    let [iroha_data_model::smart_contract::entrypoint::EntrypointValueAtomV1::Pointer(envelope)] =
        record.atoms.as_slice()
    else {
        panic!("exact Int return must contain one canonical pointer atom");
    };
    let expected_envelope =
        ivm::numeric_tlv::encode_int(&BigInt::from_i128(42)).expect("encode canonical V1 int atom");
    assert_eq!(
        envelope, &expected_envelope,
        "nested Int returns must preserve the exact canonical pointer envelope"
    );
    assert_eq!(
        ivm::numeric_tlv::decode_int_bytes(envelope).expect("decode returned Int"),
        iroha_primitives::bigint::BigInt::from_i128(42),
    );
}

#[test]
fn call_contract_quantity2_returns_exact_quantity() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_fe7ca0fe.ko"),
        1,
    );

    let amount_in = Quantity::from(10_u32);
    let min_out = Quantity::from(7_u32);
    let (result, vm, durable_state_overlay, target_ptr) = call_contract_quantity2_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "quote",
        &amount_in,
        &min_out,
    );
    assert!(result.expect("typed quantity call should succeed") > 0);
    assert!(durable_state_overlay.is_empty());
    assert_ne!(
        vm.register(10),
        target_ptr,
        "success must publish the canonical quantity result",
    );
    let tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("returned Quantity TLV");
    assert_eq!(tlv.type_id, PointerType::Quantity);
    assert_eq!(decode_quantity_leaf(&vm, vm.register(10)), amount_in,);
}

#[test]
fn call_contract_quantity2_rejects_wrong_argument_schema_without_output() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_cd71b0ac.ko"),
        1,
    );

    let (result, vm, durable_state_overlay, target_ptr) = call_contract_quantity2_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "quote",
        &Quantity::from(10_u32),
        &Quantity::from(7_u32),
    );
    assert!(
        result.is_err(),
        "field-name schema mismatch must fail closed"
    );
    assert!(durable_state_overlay.is_empty());
    assert_eq!(
        vm.register(10),
        target_ptr,
        "failed typed call must restore r10 instead of exposing child output",
    );
}

#[test]
fn call_contract_quantity2_rolls_back_state_on_wrong_return_schema() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_292205de.ko"),
        1,
    );
    grant_asset_ops_to_account(&state, &authority, caller_contract.subject_id());

    let (result, vm, durable_state_overlay, target_ptr) = call_contract_quantity2_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "quote",
        &Quantity::from(10_u32),
        &Quantity::from(7_u32),
    );
    let error = result.expect_err("non-Quantity return schema must fail closed");
    assert!(matches!(error.as_unmetered(), ivm::VMError::DecodeError));
    assert!(
        durable_state_overlay.is_empty(),
        "post-child return decoding failure must roll back all child writes",
    );
    assert_eq!(
        vm.register(10),
        target_ptr,
        "failed return decoding must not publish a child result",
    );
}

#[test]
fn call_contract_quantity2_rejects_wrong_return_schema_atom_and_pointer_type() {
    use iroha_data_model::smart_contract::entrypoint::{
        EntrypointReturnRecordV1, entrypoint_return_schema_hash_v1,
    };

    let quantity_schema = CoreHost::quantity_entrypoint_type();
    let quantity_schema_hash = entrypoint_return_schema_hash_v1(
        &norito::to_bytes(&quantity_schema).expect("encode Quantity schema"),
    );
    let int_schema =
        exact_return_type(iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::Int);
    let int_schema_hash = entrypoint_return_schema_hash_v1(
        &norito::to_bytes(&int_schema).expect("encode Int schema"),
    );
    let int_envelope = ivm::numeric_tlv::encode_int(&BigInt::from_i128(1)).expect("encode Int TLV");
    let malformed = [
        (
            "wrong schema",
            EntrypointReturnRecordV1 {
                schema_hash: int_schema_hash,
                atoms: vec![EntrypointValueAtomV1::Pointer(int_envelope.clone())],
            },
        ),
        (
            "wrong atom",
            EntrypointReturnRecordV1 {
                schema_hash: quantity_schema_hash,
                atoms: vec![EntrypointValueAtomV1::Bool(true)],
            },
        ),
        (
            "wrong pointer type",
            EntrypointReturnRecordV1 {
                schema_hash: quantity_schema_hash,
                atoms: vec![EntrypointValueAtomV1::Pointer(int_envelope)],
            },
        ),
    ];

    for (label, record) in malformed {
        let payload = norito::to_bytes(&record).expect("encode malformed return record");
        assert!(
            matches!(
                CoreHost::decode_quantity_return_envelope(&payload),
                Err(ivm::VMError::DecodeError)
            ),
            "{label} must fail closed",
        );
    }
}

#[test]
fn nested_contract_return_rejects_private_scalar_and_pointer_memory() {
    let mut private_return_program = ivm::ProgramMetadata {
        mode: ivm::ivm_mode::ZK,
        max_cycles: 32,
        ..ivm::ProgramMetadata::default()
    }
    .encode();
    private_return_program.extend_from_slice(
        &ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            u8::try_from(ivm_sys::SYSCALL_GET_PRIVATE_INPUT)
                .expect("private-input syscall fits compact SCALL"),
        )
        .to_le_bytes(),
    );
    private_return_program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let mut scalar_vm = IVM::new(10_000);
    scalar_vm.set_host(
        ivm::host::DefaultHost::with_private_inputs(vec![
            ivm::private_input::int_record(42_u64.into()).expect("encode typed private input"),
        ])
        .expect("construct bounded private-input host"),
    );
    scalar_vm
        .load_program(&private_return_program)
        .expect("load malicious private-return program");
    scalar_vm.set_register(10, 0);
    // Private-input ABI V1 tag zero selects Kotodama `int`.
    scalar_vm.set_register(11, 0);
    scalar_vm
        .run()
        .expect("malicious callee obtains its private input");
    assert!(scalar_vm.registers.tag(10));
    let int_schema =
        exact_return_type(iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::Int);
    assert!(matches!(
        CoreHost::encode_nested_contract_return(
            &scalar_vm,
            Some(&int_schema),
            iroha_data_model::smart_contract::entrypoint::MAX_ENTRYPOINT_RETURN_RECORD_BYTES,
        ),
        Err(ivm::VMError::PrivacyViolation)
    ));

    // Place a valid TLV at an intentionally unaligned stack address so its
    // eight-byte payload begins at an aligned address. A private STORE64
    // taints the payload while leaving the pointer register public; the
    // return boundary must reject the memory taint before decoding it.
    let mut pointer_vm = IVM::new(10_000);
    pointer_vm.set_zk_mode(true);
    let pointer = ivm::Memory::STACK_START + 1;
    let payload = 7_u64.to_le_bytes();
    let envelope = make_tlv(PointerType::Blob as u16, &payload);
    pointer_vm
        .store_bytes(pointer, &envelope)
        .expect("store public return envelope");
    pointer_vm.set_register(1, pointer + 7);
    pointer_vm.set_register(2, 11);
    pointer_vm.registers.set_tag(2, true);
    pointer_vm
        .execute_instruction(ivm::Instruction::Store {
            rs: 2,
            addr_reg: 1,
            offset: 0,
        })
        .expect("private stack spill");
    pointer_vm.set_register(10, pointer);
    pointer_vm.registers.set_tag(10, false);

    let blob_schema = exact_return_type(
        iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::Blob,
    );
    assert_eq!(
        CoreHost::encode_nested_contract_return(
            &pointer_vm,
            Some(&blob_schema),
            iroha_data_model::smart_contract::entrypoint::MAX_ENTRYPOINT_RETURN_RECORD_BYTES,
        ),
        Err(ivm::VMError::NoritoInvalid),
        "stack bytes are not an owned pointer-ABI object store"
    );
}

#[test]
fn nested_contract_return_rejects_repeated_pointer_amplification() {
    use iroha_data_model::smart_contract::entrypoint::{
        EntrypointListTypeNodeV1, EntrypointValueKindV1, EntrypointValueTypeNodeV1,
        EntrypointValueTypeV1, MAX_ENTRYPOINT_RETURN_RECORD_BYTES,
    };

    let payload = vec![0xA5; MAX_ENTRYPOINT_RETURN_RECORD_BYTES / 2 + 1024];
    let envelope = make_tlv(PointerType::Blob as u16, &payload);
    let mut vm = IVM::new(10_000);
    let pointer = vm
        .alloc_heap(u64::try_from(envelope.len()).expect("TLV length fits u64"))
        .expect("allocate one large public TLV");
    vm.store_bytes(pointer, &envelope)
        .expect("store one large public TLV");
    let list_layout = ivm::list::ListLayoutV1::try_new(2, 1).expect("list layout");
    let list = ivm::list::allocate_words(&mut vm, list_layout, &[vec![pointer], vec![pointer]])
        .expect("repeat one pointer in a list");
    vm.set_register(10, list);
    let schema = EntrypointValueTypeV1 {
        nodes: vec![
            EntrypointValueTypeNodeV1::List(EntrypointListTypeNodeV1 { capacity: 2 }),
            EntrypointValueTypeNodeV1::Leaf(EntrypointValueKindV1::Blob),
        ],
    };

    assert_eq!(
        CoreHost::encode_nested_contract_return(
            &vm,
            Some(&schema),
            MAX_ENTRYPOINT_RETURN_RECORD_BYTES,
        ),
        Err(ivm::VMError::DecodeError)
    );
}

#[test]
fn nested_contract_return_rejects_unaffordable_payload_before_clone() {
    use iroha_data_model::smart_contract::entrypoint::{
        EntrypointValueKindV1, EntrypointValueTypeNodeV1, EntrypointValueTypeV1,
    };

    let payload = vec![0xA5; 64 * 1024];
    let envelope = make_tlv(PointerType::Blob as u16, &payload);
    let mut vm = IVM::new(10_000);
    let pointer = vm
        .alloc_heap(u64::try_from(envelope.len()).expect("TLV length fits u64"))
        .expect("allocate child return TLV");
    vm.store_bytes(pointer, &envelope)
        .expect("store child return TLV");
    vm.set_register(10, pointer);
    let schema = EntrypointValueTypeV1 {
        nodes: vec![EntrypointValueTypeNodeV1::Leaf(EntrypointValueKindV1::Blob)],
    };

    assert_eq!(
        CoreHost::encode_nested_contract_return(&vm, Some(&schema), 1024),
        Err(ivm::VMError::OutOfGas)
    );
}

#[test]
fn nested_return_transport_cap_fills_one_clean_boundary_allocation() {
    use iroha_data_model::smart_contract::entrypoint::{
        ENTRYPOINT_RETURN_TLV_ENVELOPE_BYTES_V1, MAX_ENTRYPOINT_BOUNDARY_BYTES,
        MAX_ENTRYPOINT_RETURN_RECORD_BYTES,
    };

    assert_eq!(
        MAX_ENTRYPOINT_RETURN_RECORD_BYTES + ENTRYPOINT_RETURN_TLV_ENVELOPE_BYTES_V1,
        MAX_ENTRYPOINT_BOUNDARY_BYTES
    );
    let payload = vec![0x5A; MAX_ENTRYPOINT_RETURN_RECORD_BYTES];
    let mut exact_vm = IVM::new(10_000);
    let pointer = CoreHost::alloc_norito_bytes(&mut exact_vm, &payload)
        .expect("the exact complete boundary must fit a clean caller heap");
    assert_eq!(pointer, ivm::Memory::HEAP_START);
    let tlv = exact_vm
        .validate_tlv(pointer)
        .expect("validate exact-boundary return TLV");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    assert_eq!(tlv.payload.len(), MAX_ENTRYPOINT_RETURN_RECORD_BYTES);

    let mut oversized_vm = IVM::new(10_000);
    assert_eq!(
        CoreHost::alloc_norito_bytes(
            &mut oversized_vm,
            &vec![0x5A; MAX_ENTRYPOINT_RETURN_RECORD_BYTES + 1],
        ),
        Err(ivm::VMError::OutOfMemory)
    );
}

#[test]
fn repeated_nested_calls_reuse_prepared_artifact_and_warmed_runtime() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_7af5bb7b.ko"),
        1,
    );
    let prepared_cache = PreparedContractCache::with_capacity(2);

    let (first, _, _) = call_contract_syscall_with_prepared_cache(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "value",
        Json::new(()),
        prepared_cache.clone(),
    );
    let first_gas = first.expect("first nested call");
    let after_first = prepared_cache.stats();
    assert_eq!(after_first.misses, 1);
    assert_eq!(after_first.preparations, 1);
    assert_eq!(after_first.runtime_misses, 1);
    assert_eq!(after_first.runtime_hits, 0);
    assert_eq!(after_first.runtime_prepared_loads, 1);
    assert_eq!(after_first.runtime_template_builds, 1);
    assert_eq!(after_first.runtime_dirty_resets, 1);

    // A genuinely warm nested dispatch resolves from the immutable
    // prepared artifact and embedded interface. The world lookup checks
    // only that the binding and artifacts remain live; it does not clone
    // the deployed byte vector unless this cache lookup misses.
    let (second, _, _) = call_contract_syscall_with_prepared_cache(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "value",
        Json::new(()),
        prepared_cache.clone(),
    );
    let second_gas = second.expect("second nested call");
    assert_eq!(
        second_gas, first_gas,
        "prepared-cache warmth must not change consensus gas"
    );
    let after_second = prepared_cache.stats();
    assert_eq!(after_second.hits, after_first.hits + 1);
    assert_eq!(after_second.misses, after_first.misses);
    assert_eq!(after_second.preparations, after_first.preparations);
    assert_eq!(after_second.runtime_hits, after_first.runtime_hits + 1);
    assert_eq!(after_second.runtime_misses, after_first.runtime_misses);
    assert_eq!(
        after_second.runtime_prepared_loads,
        after_first.runtime_prepared_loads
    );
    assert_eq!(
        after_second.runtime_template_builds,
        after_first.runtime_template_builds
    );
    assert_eq!(
        after_second.runtime_dirty_resets,
        after_first.runtime_dirty_resets + 1
    );
}

#[test]
fn live_contract_view_never_falls_back_to_a_stale_binding_snapshot() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let populated_state = contract_test_state(&authority);
    let contract = install_contract(
        &populated_state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_7af5bb7b.ko"),
        7,
    );
    let stale_record = {
        let view = populated_state.view();
        crate::smartcontracts::code::fetch_bound_contract_record(&view, &contract)
            .expect("installed contract record")
    };
    let empty_state = contract_test_state(&authority);
    let empty_view = empty_state.view();
    let mut host = CoreHostImpl::new(authority);
    host.set_bound_contract_records_by_subject_snapshot(BTreeMap::from([(
        stale_record.contract_subject.clone(),
        stale_record,
    )]));
    host.set_query_state(&empty_view);

    assert!(
        host.resolve_bound_contract_dispatch_identity_by_address(&contract)
            .is_none(),
        "an authoritative live view must fail closed instead of reviving a stale snapshot"
    );
}

#[test]
fn nested_state_reads_log_the_callee_scope_not_only_the_root_scope() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_49eaa3bd.ko"),
        1,
    );

    let (result, log) = call_contract_syscall_access_log(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "value",
        Json::new(()),
    );
    result.expect("nested StateMap read");
    let logical_path = log
        .read_keys
        .iter()
        .find(|key| key.starts_with("Values/"))
        .expect("StateMap read key must be logged");
    assert!(
        !log.durable_read_paths.contains(logical_path),
        "deployed contracts must not read the raw unscoped namespace"
    );

    let callee_digest = hex::encode(Hash::new(callee_contract.to_string().as_bytes()).as_ref());
    let caller_digest = hex::encode(Hash::new(caller_contract.to_string().as_bytes()).as_ref());
    assert!(
        log.durable_read_paths
            .contains(&format!("sc/{callee_digest}/{logical_path}")),
        "selective retry must fingerprint the actual nested contract namespace"
    );
    assert!(
        !log.durable_read_paths
            .contains(&format!("sc/{caller_digest}/{logical_path}")),
        "nested reads must not be mislabeled as root-contract state"
    );
}

#[test]
fn nested_view_rollback_preserves_reads_but_discards_writes() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority).with_access_logging();
    host.state_access_log.durable_read_paths_complete = true;
    let key: StatePath = "counter".parse().expect("state key");
    host.durable_state_overlay
        .insert(key.clone(), Some(vec![1]));

    let snapshot = host.snapshot_nested_contract_call();
    host.stage_durable_state_update(key.clone(), Some(vec![9]));
    host.log_state_read_key(key.as_ref());
    host.log_state_write_key(key.as_ref());
    host.finish_nested_contract_call(
        snapshot,
        NestedContractCallOutcome::RollbackViewPreservingReads,
    )
    .expect("roll back view effects");

    assert_eq!(
        host.durable_state_overlay.get(&key),
        Some(&Some(vec![1])),
        "view state writes must not escape"
    );
    assert!(host.state_access_log.read_keys.contains(key.as_ref()));
    assert!(
        host.state_access_log
            .durable_read_paths
            .contains(key.as_ref())
    );
    assert!(!host.state_access_log.write_keys.contains(key.as_ref()));
    assert!(host.state_access_log.state_writes.is_empty());
}

#[test]
fn failed_nested_call_discards_reads_and_composed_state_changes() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority).with_access_logging();
    host.state_access_log.durable_read_paths_complete = true;
    let key: StatePath = "counter".parse().expect("state key");
    host.durable_state_overlay
        .insert(key.clone(), Some(vec![1]));

    let outer = host.snapshot_nested_contract_call();
    host.stage_durable_state_update(key.clone(), Some(vec![2]));
    let inner = host.snapshot_nested_contract_call();
    host.stage_durable_state_update(key.clone(), Some(vec![3]));
    host.log_state_read_key(key.as_ref());
    host.finish_nested_contract_call(inner, NestedContractCallOutcome::Commit)
        .expect("commit inner call into outer frame");
    assert_eq!(host.durable_state_overlay.get(&key), Some(&Some(vec![3])));

    host.finish_nested_contract_call(outer, NestedContractCallOutcome::Rollback)
        .expect("roll back outer call");
    assert_eq!(host.durable_state_overlay.get(&key), Some(&Some(vec![1])));
    assert!(!host.state_access_log.read_keys.contains(key.as_ref()));
    assert!(host.state_access_log.durable_read_paths.is_empty());
}

#[test]
fn nested_snapshot_shares_large_rollback_state_until_mutated() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority);
    let verified_transfer = Arc::clone(&host.zk_verified_transfer);
    let replay_ledger = Arc::clone(&host.axt_replay_ledger);
    let proof_cache = Arc::clone(&host.axt_proof_cache);
    host.fastpq_batch_entries = Some(Vec::new());

    let snapshot = host.snapshot_nested_contract_call();
    assert!(Arc::ptr_eq(
        &snapshot.zk_verified_transfer,
        &verified_transfer
    ));
    assert!(Arc::ptr_eq(&snapshot.axt_replay_ledger, &replay_ledger));
    assert!(Arc::ptr_eq(&snapshot.axt_proof_cache, &proof_cache));
    assert!(
        host.fastpq_batch_entries.is_none(),
        "frame-local batch storage must be moved, not cloned"
    );
    Arc::make_mut(&mut host.zk_verified_transfer).push_back([7; 32]);
    assert!(!Arc::ptr_eq(&host.zk_verified_transfer, &verified_transfer));

    host.finish_nested_contract_call(snapshot, NestedContractCallOutcome::Rollback)
        .expect("restore shared rollback state");
    assert!(Arc::ptr_eq(&host.zk_verified_transfer, &verified_transfer));
    assert!(host.zk_verified_transfer.is_empty());
    assert!(host.fastpq_batch_entries.is_some());
}

#[test]
fn dispatched_call_contract_spends_reserved_gas_and_returns_output() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_7af5bb7b.ko"),
        1,
    );
    let payload = Json::new(());
    let request_bytes = callee_contract
        .as_ref()
        .as_bytes()
        .len()
        .saturating_add("value".len());
    let gas_limit = 1_000_000;

    let (result, vm, durable_state_overlay, _) = dispatch_call_contract_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "value",
        payload,
        gas_limit,
    );

    result.expect("dispatched nested call should succeed");
    assert!(durable_state_overlay.is_empty());
    let tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("returned NoritoBytes tlv");
    let value = decode_nested_return(
        tlv.payload,
        iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::Int,
    );
    assert_eq!(value, norito::json!("42"));
    let host_overhead =
        ivm::gas::syscall_byte_gas(ivm::gas::G_CALL_CONTRACT, request_bytes, tlv.payload.len());
    assert!(
        gas_limit.saturating_sub(vm.remaining_gas()) > host_overhead,
        "outer opcode and child execution gas must be charged in addition to host overhead",
    );
}

#[test]
fn dispatched_call_contract_unaffordable_child_leaks_no_output_or_state() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_b85bbc1b.ko"),
        1,
    );
    grant_asset_ops_to_account(&state, &authority, caller_contract.subject_id());
    let payload = Json::new(());
    let request_gas = ivm::gas::syscall_byte_gas(
        ivm::gas::G_CALL_CONTRACT,
        callee_contract
            .as_ref()
            .as_bytes()
            .len()
            .saturating_add("write".len()),
        0,
    );
    // SCALL costs five gas, leaving one gas of nested-execution budget.
    let gas_limit = request_gas.saturating_add(6);

    let (result, vm, durable_state_overlay, target_ptr) = dispatch_call_contract_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "write",
        payload,
        gas_limit,
    );

    assert_eq!(result, Err(ivm::VMError::OutOfGas));
    assert!(
        durable_state_overlay.is_empty(),
        "failed child state must roll back"
    );
    assert_eq!(
        vm.register(10),
        target_ptr,
        "failed call must not publish output"
    );
    assert!(
        vm.remaining_gas() <= 1,
        "only unspent child escrow may be refunded",
    );
}

#[test]
fn dispatched_call_contract_child_failure_rolls_back_and_charges_child_gas() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_d32840e2.ko"),
        1,
    );
    grant_asset_ops_to_account(&state, &authority, caller_contract.subject_id());
    let payload = Json::new(());
    let request_gas = ivm::gas::syscall_byte_gas(
        ivm::gas::G_CALL_CONTRACT,
        callee_contract
            .as_ref()
            .as_bytes()
            .len()
            .saturating_add("fail_after_write".len()),
        0,
    );
    let gas_limit = 1_000_000;

    let (result, vm, durable_state_overlay, target_ptr) = dispatch_call_contract_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "fail_after_write",
        payload,
        gas_limit,
    );

    assert!(result.is_err(), "nested assertion should fail the syscall");
    assert!(
        durable_state_overlay.is_empty(),
        "failed child state must roll back"
    );
    assert_eq!(
        vm.register(10),
        target_ptr,
        "failed call must not publish output"
    );
    assert!(
        gas_limit.saturating_sub(vm.remaining_gas()) > request_gas,
        "failed child execution gas must remain charged",
    );
}

#[test]
fn call_contract_syscall_enforces_callee_entrypoint_permission() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_6e30eb25.ko"),
        1,
    );
    grant_named_permission_to_account(&state, &authority, caller_contract.subject_id(), "OtherOps");

    let (denied, _, _) = call_contract_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "value",
        Json::new(()),
    );
    let err = denied.expect_err("protected nested entrypoint should require AssetOps");
    assert!(matches!(err.as_unmetered(), ivm::VMError::PermissionDenied));

    grant_asset_ops_to_account(&state, &authority, caller_contract.subject_id());

    let (result, vm, durable_state_overlay) = call_contract_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "value",
        Json::new(()),
    );
    result.expect("protected nested entrypoint should run after grant");
    assert!(durable_state_overlay.is_empty());
    let tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("returned NoritoBytes tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let value = decode_nested_return(
        tlv.payload,
        iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::Int,
    );
    assert_eq!(value, norito::json!("42"));
}

#[test]
fn call_contract_syscall_rejects_runtime_managed_lifecycle_entrypoints() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/lifecycle_0695ddfa.ko"),
        1,
    );

    for selector in ["hajimari", "kaizen"] {
        let (result, _, durable_state_overlay) = call_contract_syscall(
            &state,
            &authority,
            &caller_contract,
            &callee_contract,
            selector,
            Json::new(()),
        );
        let error = result.expect_err("nested calls must not invoke lifecycle hooks");
        assert!(matches!(
            error.as_unmetered(),
            ivm::VMError::PermissionDenied
        ));
        assert!(durable_state_overlay.is_empty());
    }
}

#[test]
fn call_contract_syscall_rejects_other_entrypoints_while_hajimari_is_pending() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract_with_pending_lifecycle(
        &state,
        &authority,
        include_str!(
            "../../../../../../../fixtures/kotodama/ivm_host/awaiting_hajimari_d68e2ae3.ko"
        ),
        1,
    );

    let (result, _, durable_state_overlay) = call_contract_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "value",
        Json::new(()),
    );
    let error = result.expect_err("nested calls must wait for hajimari/始まり");
    assert!(matches!(
        error.as_unmetered(),
        ivm::VMError::PermissionDenied
    ));
    assert!(durable_state_overlay.is_empty());
}

#[test]
fn call_contract_syscall_sets_nested_authority_to_caller_contract_subject() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_60e5f803.ko"),
        1,
    );

    let (result, vm, _) = call_contract_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "who_called",
        Json::new(()),
    );
    result.expect("call_contract syscall should succeed");
    let tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("returned NoritoBytes tlv");
    let returned = decode_nested_return(
        tlv.payload,
        iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::AccountId,
    );
    assert_eq!(
        returned,
        norito::json::Value::from(caller_contract.subject_id().to_string())
    );
}

#[test]
fn call_contract_typed_views_return_exact_norito_values() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let state = contract_test_state(&authority);
    let asset_definition =
        AssetDefinitionId::new(fixture_domain_id(), "rose".parse().expect("asset name"));
    let (outer_caller, pool_contract) =
        install_typed_view_fixture(&state, &authority, &asset_definition, &authority);

    let (asset_result, asset_vm, asset_overlay) = call_contract_syscall(
        &state,
        &authority,
        &outer_caller,
        &pool_contract,
        "quote_asset",
        Json::new(()),
    );
    asset_result.expect("typed asset view should execute");
    let asset_return = asset_vm
        .memory
        .validate_tlv(asset_vm.register(10))
        .expect("typed asset view NoritoBytes");
    assert_eq!(asset_return.type_id, PointerType::NoritoBytes);
    assert_eq!(
        decode_nested_return(
            asset_return.payload,
            iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::AssetDefinitionId,
        ),
        norito::json::Value::from(asset_definition.to_string()),
    );
    assert!(asset_overlay.is_empty(), "typed asset view is read-only");

    let (account_result, account_vm, account_overlay) = call_contract_syscall(
        &state,
        &authority,
        &outer_caller,
        &pool_contract,
        "pool_account",
        Json::new(()),
    );
    account_result.expect("typed account view should execute");
    let account_return = account_vm
        .memory
        .validate_tlv(account_vm.register(10))
        .expect("typed account view NoritoBytes");
    assert_eq!(account_return.type_id, PointerType::NoritoBytes);
    assert_eq!(
        decode_nested_return(
            account_return.payload,
            iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::AccountId,
        ),
        norito::json::Value::from(authority.to_string()),
    );
    assert!(
        account_overlay.is_empty(),
        "typed account view is read-only"
    );
}

#[test]
fn call_contract_typed_view_preserves_account_identity_without_coercion() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mismatched_account: AccountId = fixture_account("bob");
    let state = contract_test_state(&authority);
    let asset_definition =
        AssetDefinitionId::new(fixture_domain_id(), "rose".parse().expect("asset name"));
    let (outer_caller, pool_contract) =
        install_typed_view_fixture(&state, &authority, &asset_definition, &authority);

    let (result, vm, durable_state_overlay) = call_contract_syscall(
        &state,
        &authority,
        &outer_caller,
        &pool_contract,
        "pool_account",
        Json::new(()),
    );
    result.expect("typed account view should execute");
    let returned = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("typed account view NoritoBytes");
    let account = decode_nested_return(
        returned.payload,
        iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::AccountId,
    );
    assert_eq!(account, norito::json::Value::from(authority.to_string()));
    assert_ne!(
        account,
        norito::json::Value::from(mismatched_account.to_string()),
        "typed AccountId returns must not be coerced through a lossy representation",
    );
    assert!(durable_state_overlay.is_empty(), "typed view is read-only");
}

#[test]
fn registered_manifest_cannot_relabel_effectful_entrypoint_as_view() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let state = contract_test_state(&authority);
    let caller = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/view_caller_35251d6e.ko"),
        0,
    );
    let callee = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/effectful_view_339e5473.ko"),
        1,
    );
    grant_named_permission_to_account(&state, &authority, authority.clone(), "NestedView");
    grant_named_permission_to_account(&state, &authority, caller.subject_id(), "NestedView");
    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    let seed_payload = Json::from_str_norito(r#"{"value":"5"}"#).expect("seed payload");
    execute_contract_call_transaction(
        &state,
        &authority,
        &fixture_signing_keypair(&authority),
        contract_invocation_from_json(&state, callee.clone(), "seed", &seed_payload),
        &mut ivm_cache,
    );

    // The embedded, verified contract interface is the execution authority.
    // Corrupt the separately registered manifest after deployment and prove
    // that it cannot relabel effectful bytecode as a view whose effects the
    // nested-call boundary would silently roll back.
    let record = crate::smartcontracts::code::fetch_bound_contract_record(&state.view(), &callee)
        .expect("installed effectful contract record");
    let mut malicious_manifest = record.manifest;
    let descriptor = malicious_manifest
        .entrypoints
        .as_mut()
        .and_then(|entrypoints| {
            entrypoints
                .iter_mut()
                .find(|descriptor| descriptor.name == "increment_then_return")
        })
        .expect("effectful entrypoint descriptor");
    descriptor.kind = iroha_data_model::smart_contract::manifest::EntryPointKind::View;
    malicious_manifest.provenance = None;
    malicious_manifest = malicious_manifest.signed(&fixture_signing_keypair(&authority));

    let next_height = u64::try_from(state.view().height() + 1)
        .ok()
        .and_then(core::num::NonZeroU64::new)
        .expect("next block height must fit in u64 and be non-zero");
    let mut block = state.block(BlockHeader::new(next_height, None, None, None, 0, 0));
    let mut tx = block.transaction();
    tx.world
        .contract_manifests
        .insert(record.code_hash, malicious_manifest);
    tx.apply();
    block
        .commit()
        .expect("commit adversarial registered-manifest mutation");

    for _ in 0..2 {
        let (result, vm, durable_state_overlay) = call_contract_syscall(
            &state,
            &authority,
            &caller,
            &callee,
            "increment_then_return",
            Json::new(()),
        );
        result.expect("the embedded kotoage entrypoint remains transaction-capable");
        let returned = vm
            .memory
            .validate_tlv(vm.register(10))
            .expect("entrypoint result NoritoBytes");
        assert_eq!(decode_nested_int(returned.payload), 6);
        assert!(
            !durable_state_overlay.is_empty(),
            "a forged external view label must not roll back an embedded kotoage effect",
        );
    }
}

#[test]
fn contract_view_of_persisted_account_state_returns_account_tlv() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let state = contract_test_state(&authority);
    let source = include_str!(
        "../../../../../../../fixtures/kotodama/ivm_host/stored_account_view_f0605e5f.ko"
    );
    let contract = install_contract(&state, &authority, source, 0);
    grant_asset_ops_to_account(&state, &authority, authority.clone());
    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    let bind_payload = Json::from_str_norito(&format!(r#"{{"account_id":"{}"}}"#, authority))
        .expect("bind payload");
    execute_contract_call_transaction(
        &state,
        &authority,
        &fixture_signing_keypair(&authority),
        contract_invocation_from_json(&state, contract.clone(), "bind", &bind_payload),
        &mut ivm_cache,
    );

    let (code, _manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(source)
        .expect("compile source with manifest");
    let parsed = ivm::ProgramMetadata::parse(&code).expect("parse program metadata");
    let prefix_len = parsed.prefix_len() as u64;
    let descriptor = parsed
        .contract_interface
        .as_ref()
        .expect("contract interface")
        .entrypoints
        .iter()
        .find(|candidate| candidate.name == "stored")
        .expect("stored view descriptor");
    assert!(matches!(
        descriptor.kind,
        iroha_data_model::smart_contract::manifest::EntryPointKind::View
    ));
    let entry_pc = prefix_len + descriptor.entry_pc;

    let view = state.view();
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    host.set_durable_state_snapshot_from_world(view.world());
    host.set_contract_runtime_context(Some(fixture_contract_context(contract, None, "stored")));
    let mut vm = IVM::new(1_000_000);
    vm.load_program(&code).expect("load program");
    vm.set_register(1, vm.memory.code_len());
    vm.set_program_counter(entry_pc).expect("seek stored view");
    vm.run_with_host(&mut host).expect("run stored view");

    let tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("stored view return tlv");
    assert_eq!(tlv.type_id, PointerType::AccountId);
    let returned: AccountId =
        norito::decode_from_bytes(tlv.payload).expect("decode stored account");
    assert_eq!(returned, authority);
}

#[test]
fn call_contract_syscall_unit_return_survives_unaligned_requested_stack_limit() {
    struct StackLimitGuard {
        guest_limit: u64,
        budget_limit: u64,
    }

    impl Drop for StackLimitGuard {
        fn drop(&mut self) {
            ivm::set_guest_stack_limit(self.guest_limit);
            ivm::Memory::set_stack_budget_limit(self.budget_limit);
        }
    }

    crate::test_alias::ensure();
    let _stack_guard = StackLimitGuard {
        guest_limit: ivm::guest_stack_limit(),
        budget_limit: ivm::Memory::stack_budget_limit(),
    };
    ivm::set_guest_stack_limit(0x60a04);
    ivm::Memory::set_stack_budget_limit(0x60a04);

    let authority: AccountId = fixture_account("alice");
    let state = contract_test_state(&authority);
    let caller_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/caller_d22aae0e.ko"),
        0,
    );
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_ca293482.ko"),
        1,
    );
    grant_asset_ops_to_account(&state, &authority, caller_contract.subject_id());

    let payload = Json::from(norito::json!({
        "backlog_value": "3",
        "safe_mode_value": "1"
    }));
    let (result, vm, durable_state_overlay) = call_contract_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "report",
        payload,
    );

    result.expect("unit nested contract call should succeed");
    assert_eq!(vm.register(10), 0, "unit return should clear r10");
    assert!(
        durable_state_overlay
            .keys()
            .any(|key| key.as_ref().ends_with("/backlog")),
        "state overlay should include nested unit-return writes",
    );
    assert!(
        durable_state_overlay
            .keys()
            .any(|key| key.as_ref().ends_with("/safe_mode")),
        "state overlay should include all nested unit-return writes",
    );
}

#[test]
fn call_contract_syscall_rolls_back_failed_nested_state_mutation() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_604a066f.ko"),
        1,
    );
    grant_asset_ops_to_account(&state, &authority, caller_contract.subject_id());

    let (result, _vm, durable_state_overlay) = call_contract_syscall(
        &state,
        &authority,
        &caller_contract,
        &callee_contract,
        "fail_after_write",
        Json::new(()),
    );
    assert!(result.is_err(), "nested contract call should fail");
    assert!(
        durable_state_overlay.is_empty(),
        "failed nested call must not leak contract-state writes",
    );
}

#[test]
fn call_contract_syscall_rolls_back_when_return_encoding_fails() {
    let (authority, state, caller_contract) = contract_caller_test_fixture();
    let callee_contract = install_contract_with_interface(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_085bef1c.ko"),
        1,
        |interface| {
            let descriptor = interface
                .entrypoints
                .iter_mut()
                .find(|entrypoint| entrypoint.name == "write_then_return")
                .expect("callee entrypoint descriptor");
            // Force post-child decoding to interpret the returned Int TLV
            // as an AccountId TLV after the state write.
            descriptor.return_type = Some("AccountId".to_owned());
            descriptor.return_schema = Some(exact_return_type(
                iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::AccountId,
            ));
        },
    );
    grant_asset_ops_to_account(&state, &authority, caller_contract.subject_id());

    let view = state.view();
    let caller_context = fixture_contract_context(caller_contract.clone(), None, "invoke");
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    host.set_durable_state_snapshot_from_world(view.world());
    host.set_contract_runtime_context(Some(caller_context.clone()));
    host.set_contract_entrypoint_authorization(Some(
        fixture_contract_authorization_for_entrypoint(
            &state,
            &authority,
            &caller_contract,
            &caller_context.entrypoint,
        ),
    ));
    let mut vm = metadata_only_vm(1_000_000);
    let target_ptr = store_tlv(
        &mut vm,
        PointerType::Blob,
        callee_contract.as_ref().as_bytes(),
    );
    let entrypoint_ptr = store_tlv(&mut vm, PointerType::Blob, b"write_then_return");
    vm.set_register(10, target_ptr);
    vm.set_register(11, entrypoint_ptr);
    vm.set_register(12, 0);

    let err = host
        .syscall(ivm_sys::SYSCALL_CALL_CONTRACT, &mut vm)
        .expect_err("mismatched return schema must fail");

    assert!(
        matches!(err.as_unmetered(), ivm::VMError::DecodeError),
        "a signed return-schema/type mismatch must be reported as a decode error: {err:?}",
    );
    assert_eq!(
        host.authority, authority,
        "outer authority must be restored"
    );
    let restored_context = host
        .current_contract_runtime_context
        .as_ref()
        .expect("outer contract frame must be restored");
    assert_eq!(
        restored_context.contract_address,
        caller_context.contract_address
    );
    assert_eq!(
        restored_context.contract_subject,
        caller_context.contract_subject
    );
    assert_eq!(
        restored_context.contract_alias,
        caller_context.contract_alias
    );
    assert_eq!(restored_context.entrypoint, caller_context.entrypoint);
    assert!(host.durable_state_overlay.is_empty());
    assert!(host.queued.is_empty());
}

#[test]
fn call_contract_syscall_accepts_only_exact_public_norito_argument_records() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let state = contract_test_state(&authority);
    let caller_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/caller_d22aae0e.ko"),
        0,
    );
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_9a41244e.ko"),
        1,
    );
    let payload = Json::from(norito::json!({ "value": "7" }));
    let valid_record =
        encoded_contract_arguments_from_json(&state, &callee_contract, "echo", &payload)
            .expect("parameterized entrypoint record");
    let mut wrong_record: iroha_data_model::smart_contract::entrypoint::EntrypointArgumentRecordV1 =
        norito::decode_from_bytes(&valid_record).expect("decode test argument record");
    wrong_record.schema_hash[0] ^= 0x80;
    let wrong_record = norito::to_bytes(&wrong_record).expect("encode wrong-schema record");

    let invoke = |entrypoint: &str,
                  argument: Option<(PointerType, &[u8])>,
                  private_register: Option<usize>|
     -> Result<u64, ivm::VMError> {
        let view = state.view();
        let mut host = CoreHostImpl::new(authority.clone());
        host.set_query_state(&view);
        host.set_contract_runtime_context(Some(fixture_contract_context(
            caller_contract.clone(),
            None,
            "invoke",
        )));
        host.set_contract_entrypoint_authorization(Some(fixture_contract_authorization(
            &state,
            &authority,
            &caller_contract,
        )));
        let mut vm = metadata_only_vm(1_000_000);
        let target = store_tlv(
            &mut vm,
            PointerType::Blob,
            callee_contract.as_ref().as_bytes(),
        );
        let selector = store_tlv(&mut vm, PointerType::Blob, entrypoint.as_bytes());
        let argument = argument.map_or(0, |(pointer_type, bytes)| {
            store_tlv(&mut vm, pointer_type, bytes)
        });
        vm.set_register(10, target);
        vm.set_register(11, selector);
        vm.set_register(12, argument);
        if let Some(private_register) = private_register {
            vm.set_zk_mode(true);
            vm.registers.set_tag(private_register, true);
        }
        host.syscall(ivm_sys::SYSCALL_CALL_CONTRACT, &mut vm)
    };

    ivm::reset_argument_record_decode_count();
    invoke(
        "echo",
        Some((PointerType::NoritoBytes, &valid_record)),
        None,
    )
    .expect("exact argument record must execute");
    assert_eq!(
        ivm::argument_record_decode_count(),
        1,
        "the VM-to-VM argument record must be decoded exactly once"
    );

    let legacy_json = norito_blob(&payload);
    for (label, entrypoint, argument) in [
        (
            "legacy JSON transport",
            "echo",
            Some((PointerType::Json, legacy_json.as_slice())),
        ),
        ("missing parameter record", "echo", None),
        (
            "unexpected zero-parameter record",
            "no_args",
            Some((PointerType::NoritoBytes, valid_record.as_slice())),
        ),
    ] {
        let error = invoke(entrypoint, argument, None)
            .expect_err("non-canonical nested argument transport must fail");
        assert!(
            matches!(
                error.as_unmetered(),
                ivm::VMError::DecodeError
                    | ivm::VMError::NoritoInvalid
                    | ivm::VMError::PermissionDenied
            ),
            "{label} produced unexpected error: {error:?}"
        );
    }

    let error = invoke(
        "echo",
        Some((PointerType::NoritoBytes, wrong_record.as_slice())),
        None,
    )
    .expect_err("schema-substituted nested argument record must fail");
    assert!(
        matches!(error.as_unmetered(), ivm::VMError::PermissionDenied),
        "a schema-authentication mismatch must fail closed: {error:?}"
    );

    for private_register in [10, 11, 12] {
        let error = invoke("no_args", None, Some(private_register))
            .expect_err("private call inputs must not cross the host boundary");
        assert!(
            matches!(error.as_unmetered(), ivm::VMError::PrivacyViolation),
            "private r{private_register} produced unexpected error: {error:?}"
        );
    }
}

#[test]
fn core_host_rejects_raw_private_witness_transport_without_mutation() {
    let authority = fixture_account("alice");
    let mut host = CoreHost::new(authority);
    let mut vm = IVM::new(10_000);
    vm.set_zk_mode(true);
    vm.set_register(10, 0);
    // Private-input ABI V1 tag zero selects Kotodama `int`.
    vm.set_register(11, 0);

    let registers_before = vm.registers.snapshot();
    let tags_before = vm.registers.snapshot_tags();
    let memory_root_before = vm.memory.current_root();

    assert_eq!(
        host.prepare_syscall(ivm_sys::SYSCALL_GET_PRIVATE_INPUT, &vm),
        Err(ivm::VMError::PermissionDenied),
        "consensus quote preparation must not expose the prover/test witness transport"
    );
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_GET_PRIVATE_INPUT, &mut vm),
        Err(ivm::VMError::PermissionDenied),
        "a direct host call must remain fail-closed if entrypoint admission is bypassed"
    );

    assert_eq!(vm.registers.snapshot(), registers_before);
    assert_eq!(vm.registers.snapshot_tags(), tags_before);
    assert_eq!(vm.memory.current_root(), memory_root_before);
    assert!(host.queued.is_empty());
    assert!(host.durable_state_overlay.is_empty());
}

#[test]
fn call_contract_syscall_checks_affordability_before_state_lookup_or_decode() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let contract_address = derive_fixture_contract_address(&authority, 404)
        .expect("derive unavailable target address");
    let selector = "missing";
    let request_bytes = contract_address
        .as_ref()
        .as_bytes()
        .len()
        .saturating_add(selector.len());
    let request_gas = ivm::gas::syscall_byte_gas(ivm::gas::G_CALL_CONTRACT, request_bytes, 0);
    let mut host = CoreHost::new(authority.clone());
    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract_address.clone(),
        None,
        "invoke",
    )));
    host.set_contract_entrypoint_authorization(Some(ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        "invoke".to_owned(),
        None,
        &crate::smartcontracts::code::BoundContractIdentity {
            contract_address: contract_address.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash: Hash::new(b"unavailable caller contract"),
        },
    )));
    let mut vm = metadata_only_vm(request_gas.saturating_sub(1));
    let target = store_tlv(
        &mut vm,
        PointerType::Blob,
        contract_address.as_ref().as_bytes(),
    );
    let selector = store_tlv(&mut vm, PointerType::Blob, selector.as_bytes());
    vm.set_register(10, target);
    vm.set_register(11, selector);
    vm.set_register(12, 0);
    ivm::reset_argument_record_decode_count();

    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_CALL_CONTRACT, &mut vm),
        Err(ivm::VMError::OutOfGas),
        "unaffordable calls must fail before the absent query state is consulted"
    );
    assert_eq!(ivm::argument_record_decode_count(), 0);
}

#[test]
fn call_contract_syscall_preserves_root_and_nested_transfer_authorities_in_artifacts() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let asset_def_id: AssetDefinitionId =
        AssetDefinitionId::new(fixture_domain_id(), "rose".parse().expect("asset name"));
    let domain = Domain::new(fixture_domain_id()).build(&authority);
    let account = build_fixture_account(&authority, &authority);
    let asset_def = AssetDefinition::numeric(asset_def_id.clone()).build(&authority);
    let source_asset_id = AssetId::of(asset_def_id.clone(), authority.clone());
    let source_asset = Asset::new(source_asset_id.clone(), Quantity::from(5_u32));
    let mut world = World::with_assets([domain], [account], [asset_def], [source_asset], []);
    let mut permissions = Permissions::new();
    assert!(permissions.insert(
        iroha_executor_data_model::permission::smart_contract::CanRegisterSmartContractCode.into(),
    ));
    world
        .account_permissions_mut_for_testing()
        .insert(authority.clone(), permissions);
    let state = test_state(world);
    let caller_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/caller_d22aae0e.ko"),
        0,
    );
    let callee_contract = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/callee_74ae7b11.ko"),
        1,
    );
    grant_asset_ops_to_account(&state, &authority, caller_contract.subject_id());

    let view = state.view();
    let caller_context = fixture_contract_context(caller_contract.clone(), None, "open_position");
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    host.set_durable_state_snapshot_from_world(view.world());
    host.set_contract_runtime_context(Some(caller_context.clone()));
    host.set_contract_entrypoint_authorization(Some(
        fixture_contract_authorization_for_entrypoint(
            &state,
            &authority,
            &caller_contract,
            &caller_context.entrypoint,
        ),
    ));
    let mut vm = metadata_only_vm(1_000_000);

    let amount = Quantity::from(3_u32);
    let from_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&authority));
    let to_ptr = store_tlv(
        &mut vm,
        PointerType::AccountId,
        &norito_blob(&caller_contract.subject_id()),
    );
    let asset_ptr = store_tlv(
        &mut vm,
        PointerType::AssetDefinitionId,
        &norito_blob(&asset_def_id),
    );
    let amount_ptr = store_quantity(&mut vm, &amount);
    let dataspace_ptr = store_tlv(
        &mut vm,
        PointerType::DataSpaceId,
        &norito::to_bytes(&DataSpaceId::UNIVERSAL).expect("encode dataspace"),
    );
    vm.set_register(10, from_ptr);
    vm.set_register(11, to_ptr);
    vm.set_register(12, asset_ptr);
    vm.set_register(13, amount_ptr);
    vm.set_register(14, dataspace_ptr);
    host.syscall(ivm_sys::SYSCALL_TRANSFER_ASSET_SCOPED, &mut vm)
        .expect("root transfer should enqueue");

    let nested_target = callee_contract.subject_id().to_string();
    let nested_asset = asset_def_id.to_string();
    let nested_payload = Json::from(norito::json!({
        "target": nested_target,
        "asset": nested_asset,
        "amount": "3"
    }));
    let target_ptr = store_tlv(
        &mut vm,
        PointerType::Blob,
        callee_contract.as_ref().as_bytes(),
    );
    let entrypoint_ptr = store_tlv(&mut vm, PointerType::Blob, b"pull_into_vault");
    let (payload_ptr, _) = store_contract_arguments_from_json(
        &mut vm,
        &state,
        &callee_contract,
        "pull_into_vault",
        &nested_payload,
    );
    vm.set_register(10, target_ptr);
    vm.set_register(11, entrypoint_ptr);
    vm.set_register(12, payload_ptr);
    host.syscall(ivm_sys::SYSCALL_CALL_CONTRACT, &mut vm)
        .expect("nested call should succeed");

    let artifacts = host
        .into_execution_artifacts(Some(caller_context))
        .expect("extract execution artifacts");

    let next_height = u64::try_from(state.view().height() + 1)
        .ok()
        .and_then(core::num::NonZeroU64::new)
        .expect("next block height");
    let mut block = state.block(BlockHeader::new(next_height, None, None, None, 0, 0));
    let mut stx = block.transaction();
    artifacts
        .apply_to_transaction(&mut stx, &authority)
        .expect("root and nested transfers should apply");

    let authority_balance = stx
        .world
        .asset(&source_asset_id)
        .expect("authority asset remains")
        .value()
        .clone();
    let caller_asset_id = AssetId::of(asset_def_id.clone(), caller_contract.subject_id());
    let callee_asset_id = AssetId::of(asset_def_id, callee_contract.subject_id());
    let callee_balance = stx
        .world
        .asset(&callee_asset_id)
        .expect("callee contract asset exists")
        .value()
        .clone();
    assert_eq!(authority_balance.as_ref(), &Quantity::from(2_u32));
    assert!(
        stx.world.asset(&caller_asset_id).is_err(),
        "fully drained caller balance should remove the asset entry",
    );
    assert_eq!(callee_balance.as_ref(), &Quantity::from(3_u32));
}

#[test]
fn contract_call_transaction_account_id_alias_shorthand_uses_current_binding() {
    assert_alias_payout_uses_current_binding(AliasCurrentBindingCase {
        scope: AliasPayoutScope::Domainless,
        recipient_expr: r#"AccountId::parse("merchant@paynet")"#,
        initial_call_hash: None,
        initial_transaction_hash: None,
        rebind_call_hash: Some(0xB2),
    });
}

#[test]
fn contract_call_transaction_resolve_account_alias_builtin_uses_current_binding() {
    assert_alias_payout_uses_current_binding(AliasCurrentBindingCase {
        scope: AliasPayoutScope::Domainless,
        recipient_expr: r#"ledger::account::resolve_alias("merchant@paynet")"#,
        initial_call_hash: Some(0xB3),
        initial_transaction_hash: None,
        rebind_call_hash: None,
    });
}

#[test]
fn contract_call_transaction_domain_qualified_resolve_account_alias_builtin_uses_current_binding() {
    assert_alias_payout_uses_current_binding(AliasCurrentBindingCase {
        scope: AliasPayoutScope::DomainQualified,
        recipient_expr: r#"ledger::account::resolve_alias("merchant@bank.paynet")"#,
        initial_call_hash: Some(0xB4),
        initial_transaction_hash: Some(0xF4),
        rebind_call_hash: None,
    });
}

#[test]
fn contract_call_transaction_resolve_account_alias_builtin_without_permission_is_rejected() {
    assert_domainless_alias_without_permission_is_rejected();
}

#[test]
fn contract_call_transaction_resolve_account_alias_builtin_without_binding_is_rejected() {
    assert_alias_payout_without_binding(
        AliasPayoutScope::Domainless,
        r#"ledger::account::resolve_alias("merchant@paynet")"#,
        None,
        None,
    );
}

#[test]
fn contract_call_transaction_resolve_account_alias_builtin_invalid_literal_is_rejected() {
    assert_invalid_alias_payout_literal(r#"ledger::account::resolve_alias("merchant@")"#);
}

#[test]
fn contract_call_transaction_domain_qualified_resolve_account_alias_builtin_without_domain_permission_is_rejected()
 {
    assert_domain_alias_permission_case(
        r#"ledger::account::resolve_alias("merchant@bank.paynet")"#,
        false,
        0xD1,
        0xF5,
    );
}

#[test]
fn contract_call_transaction_account_id_alias_shorthand_without_binding_is_rejected() {
    assert_alias_payout_without_binding(
        AliasPayoutScope::Domainless,
        r#"AccountId::parse("merchant@paynet")"#,
        None,
        None,
    );
}

#[test]
fn contract_call_transaction_account_id_alias_shorthand_invalid_literal_is_rejected() {
    assert_invalid_alias_payout_literal(r#"AccountId::parse("merchant@")"#);
}

#[test]
fn contract_call_transaction_domain_qualified_account_id_alias_shorthand_without_domain_permission_is_rejected()
 {
    assert_domain_alias_permission_case(
        r#"AccountId::parse("merchant@bank.paynet")"#,
        false,
        0xD2,
        0xF6,
    );
}

#[test]
fn contract_call_transaction_domain_qualified_account_id_alias_shorthand_accepts_domain_permission_without_dataspace_permission()
 {
    assert_domain_alias_permission_case(
        r#"AccountId::parse("merchant@bank.paynet")"#,
        true,
        0xD3,
        0xF7,
    );
}

#[test]
fn contract_call_transaction_domain_qualified_account_id_alias_shorthand_without_binding_is_rejected()
 {
    assert_alias_payout_without_binding(
        AliasPayoutScope::DomainQualified,
        r#"AccountId::parse("merchant@bank.paynet")"#,
        Some(0xD4),
        Some(0xF8),
    );
}

#[test]
fn contract_call_transaction_domain_qualified_resolve_account_alias_builtin_without_binding_is_rejected()
 {
    assert_alias_payout_without_binding(
        AliasPayoutScope::DomainQualified,
        r#"ledger::account::resolve_alias("merchant@bank.paynet")"#,
        Some(0xD5),
        Some(0xF9),
    );
}

#[test]
fn contract_call_transaction_domain_qualified_resolve_account_alias_builtin_accepts_domain_permission_without_dataspace_permission()
 {
    assert_domain_alias_permission_case(
        r#"ledger::account::resolve_alias("merchant@bank.paynet")"#,
        true,
        0xD6,
        0xFA,
    );
}

#[test]
fn contract_call_transaction_domain_qualified_resolve_account_alias_builtin_invalid_literal_is_rejected()
 {
    assert_invalid_alias_payout_literal(r#"ledger::account::resolve_alias("merchant@bank.")"#);
}

#[test]
fn contract_call_transaction_domain_qualified_account_id_alias_shorthand_invalid_literal_is_rejected()
 {
    assert_invalid_alias_payout_literal(r#"AccountId::parse("merchant@bank.")"#);
}

#[test]
fn contract_call_transaction_domain_qualified_account_id_alias_shorthand_uses_current_binding() {
    assert_alias_payout_uses_current_binding(AliasCurrentBindingCase {
        scope: AliasPayoutScope::DomainQualified,
        recipient_expr: r#"AccountId::parse("merchant@bank.paynet")"#,
        initial_call_hash: Some(0xD7),
        initial_transaction_hash: Some(0xFB),
        rebind_call_hash: None,
    });
}

#[test]
fn host_execution_artifacts_apply_queued_uses_queued_authority_snapshot() {
    crate::test_alias::ensure();
    let outer_authority = fixture_account("alice");
    let nested_authority = fixture_account("bob");
    let recipient = fixture_account("carol");
    let domain = Domain::new(fixture_domain_id()).build(&outer_authority);
    let outer_account = build_fixture_account(&outer_authority, &outer_authority);
    let nested_account = build_fixture_account(&nested_authority, &outer_authority);
    let recipient_account = build_fixture_account(&recipient, &outer_authority);
    let asset_def_id: AssetDefinitionId =
        AssetDefinitionId::new(fixture_domain_id(), "rose".parse().expect("asset name"));
    let asset_def = AssetDefinition::numeric(asset_def_id.clone()).build(&outer_authority);
    let source_asset_id = AssetId::of(asset_def_id.clone(), nested_authority.clone());
    let source_asset = Asset::new(source_asset_id.clone(), Quantity::from(5_u32));
    let world = World::with_assets(
        [domain],
        [outer_account, nested_account, recipient_account],
        [asset_def],
        [source_asset],
        [],
    );
    let state = test_state(world);
    let genesis_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    state
        .block(genesis_header)
        .commit()
        .expect("commit bootstrap block");
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut stx = block.transaction();

    let artifacts = HostExecutionArtifacts {
        queued: vec![QueuedInstruction {
            instruction: InstructionBox::from(Transfer::asset_quantity(
                source_asset_id.clone(),
                1_u32,
                recipient.clone(),
            )),
            authority: nested_authority.clone(),
            contract_runtime_context: None,
            entrypoint_authorization: None,
        }],
        entrypoint_authorization: None,
        confidential_gas_delta: 0,
        completed_axt: Vec::new(),
        durable_state_overlay: BTreeMap::new(),
        durable_state_authorizations: BTreeMap::new(),
    };

    let grouped = artifacts.queued_instructions_by_authority();
    assert_eq!(grouped.len(), 1);
    assert_eq!(grouped.get(&nested_authority).map(Vec::len), Some(1));
    assert!(!grouped.contains_key(&outer_authority));

    artifacts
        .apply_to_transaction(&mut stx, &outer_authority)
        .expect("queued instruction should execute under queued authority");

    let source_balance = stx
        .world
        .asset(&source_asset_id)
        .expect("source asset remains")
        .value()
        .clone();
    let recipient_asset_id = AssetId::of(asset_def_id, recipient);
    let recipient_balance = stx
        .world
        .asset(&recipient_asset_id)
        .expect("recipient asset created")
        .value()
        .clone();
    assert_eq!(source_balance.as_ref(), &Quantity::from(4_u32));
    assert_eq!(recipient_balance.as_ref(), &Quantity::from(1_u32));
}

#[test]
fn host_execution_artifacts_reject_foreign_durable_path_before_any_write() {
    crate::test_alias::ensure();
    let authority = fixture_account("alice");
    let state = contract_test_state(&authority);
    let contract_address = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/durable_owner_492853d6.ko"),
        411,
    );
    let identity = crate::smartcontracts::code::fetch_bound_contract_identity(
        &state.view(),
        &contract_address,
    )
    .expect("installed contract identity");
    let authorization = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        "inspect".to_owned(),
        None,
        &identity,
    );
    let foreign_digest = hex::encode(Hash::new(b"foreign durable owner").as_ref());
    let foreign_path: StatePath = format!("sc/{foreign_digest}/counter")
        .parse()
        .expect("foreign durable path");
    assert!(!authorization.owns_durable_state_path(&foreign_path));

    let artifacts = HostExecutionArtifacts {
        queued: Vec::new(),
        entrypoint_authorization: Some(authorization.clone()),
        confidential_gas_delta: 0,
        completed_axt: Vec::new(),
        durable_state_overlay: BTreeMap::from([(foreign_path.clone(), Some(vec![1]))]),
        durable_state_authorizations: BTreeMap::from([(foreign_path.clone(), Some(authorization))]),
    };
    let next_height = u64::try_from(state.view().height() + 1)
        .ok()
        .and_then(core::num::NonZeroU64::new)
        .expect("next block height");
    let mut block = state.block(BlockHeader::new(next_height, None, None, None, 0, 0));
    let mut transaction = block.transaction();

    let error = artifacts
        .apply_to_transaction(&mut transaction, &authority)
        .expect_err("foreign durable path must fail closed");
    assert!(
        error.to_string().contains("does not belong"),
        "unexpected durable ownership error: {error}"
    );
    assert!(
        transaction
            .world
            .smart_contract_state
            .get(&foreign_path)
            .is_none(),
        "foreign durable authorization must apply zero writes"
    );
}

#[test]
fn identical_queued_artifacts_do_not_reuse_call_hash_across_committed_fragments() {
    crate::test_alias::ensure();
    let authority = fixture_account("alice");
    let queued = vec![QueuedInstruction {
        instruction: InstructionBox::from(Log::new(
            iroha_logger::Level::INFO,
            "identical internal artifact".to_owned(),
        )),
        authority,
        contract_runtime_context: None,
        entrypoint_authorization: None,
    }];
    let state = test_state(World::new());
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);

    let first_hash = {
        let mut transaction = block.transaction();
        HostExecutionArtifacts::seed_queued_call_hash_if_missing(&mut transaction, &queued)
            .expect("seed first queued call hash");
        let hash = transaction.tx_call_hash.expect("first call hash");
        transaction.apply();
        hash
    };
    let second_hash = {
        let mut transaction = block.transaction();
        HostExecutionArtifacts::seed_queued_call_hash_if_missing(&mut transaction, &queued)
            .expect("seed second queued call hash");
        let hash = transaction.tx_call_hash.expect("second call hash");
        transaction.apply();
        hash
    };

    assert_ne!(
        first_hash, second_hash,
        "the committed-fragment position must distinguish identical internal executions"
    );
}

pub(super) fn begin_axt_envelope(
    host: &mut CoreHost,
    vm: &mut IVM,
    descriptor: &axt::AxtDescriptor,
) {
    let descriptor_bytes = norito_blob(descriptor);
    let desc_ptr = store_tlv(vm, PointerType::AxtDescriptor, &descriptor_bytes);
    vm.set_register(10, desc_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_AXT_BEGIN, vm),
        Ok(CoreHost::axt_gas(descriptor_bytes.len())),
        "AXT_BEGIN should seed envelope state"
    );
}

#[test]
fn backend_label_prefers_stored_vk_backend_and_prefix() {
    crate::test_alias::ensure();
    let id = VerifyingKeyId::new("halo2/ipa", "test_circuit");
    let mut rec = VerifyingKeyRecord::new_with_owner(
        1,
        "halo2/ipa:test_circuit",
        None,
        "ns",
        BackendTag::Halo2IpaPasta,
        "pallas",
        [0u8; 32],
        [1u8; 32],
    );
    // When no stored VK bytes are present, use the registry key backend.
    assert_eq!(
        CoreHost::backend_label_for_record(&id, &rec),
        "halo2/ipa".to_string()
    );
    // Stored VK backend must override the circuit prefix.
    rec.key = Some(VerifyingKeyBox::new("custom/backend".into(), vec![1, 2, 3]));
    assert_eq!(
        CoreHost::backend_label_for_record(&id, &rec),
        "custom/backend".to_string()
    );
}

#[test]
fn set_verifying_keys_accepts_keyless_record_backend_from_registry_key() {
    crate::test_alias::ensure();
    let mut host = CoreHost::new(fixture_account("alice"));
    let commitment = [0x77; 32];
    let mut rec = active_vk_record(
        commitment,
        [0x42; 32],
        "halo2/ipa",
        "kagemusha-recursive-spend-step-ep-two-parent-operation-protocol-v2",
        "core",
        Vec::new(),
    );
    rec.key = None;

    let mut map = BTreeMap::new();
    map.insert(
        VerifyingKeyId::new(
            "halo2/ipa",
            "kagemusha-recursive-spend-step-ep-two-parent-operation-protocol-v2",
        ),
        rec,
    );

    host.set_verifying_keys(map)
        .expect("keyless record should use the registry backend label");
}

#[test]
fn load_vk_record_any_namespace_uses_keyless_registry_backend() {
    crate::test_alias::ensure();
    let mut host = CoreHost::new(fixture_account("alice"));
    let commitment = [0x78; 32];
    let mut rec = active_vk_record(
        commitment,
        [0x42; 32],
        "halo2/ipa",
        "kagemusha-recursive-spend-step-eq-two-parent-operation-protocol-v2",
        "core",
        Vec::new(),
    );
    rec.key = None;

    let mut map = BTreeMap::new();
    map.insert(
        VerifyingKeyId::new(
            "halo2/ipa",
            "kagemusha-recursive-spend-step-eq-two-parent-operation-protocol-v2",
        ),
        rec,
    );
    host.set_verifying_keys(map)
        .expect("keyless record should be accepted");

    let prepared = host
        .load_vk_record_any_namespace(commitment)
        .expect("commitment should resolve");
    assert_eq!(prepared.backend_label.as_ref(), "halo2/ipa");
}

#[test]
fn prepared_vk_index_shares_records_and_caches_ipa_metadata() {
    crate::test_alias::ensure();
    let mut host = CoreHost::new(fixture_account("alice"));
    let backend = "halo2/ipa";
    let vk_bytes = minimal_zk1_vk_bytes(9);
    let commitment = CoreHost::hash_vk_bytes(backend, &vk_bytes);
    let id = VerifyingKeyId::new(backend, "cached-vk");
    let rec = active_vk_record(
        commitment,
        [0x42; 32],
        backend,
        "halo2/ipa:cached-circuit",
        "core",
        vk_bytes,
    );
    host.set_verifying_keys(BTreeMap::from([(id.clone(), rec)]))
        .expect("install prepared verifier key");

    let registry_record = host.verifying_keys.get(&id).expect("registry record");
    let prepared = host
        .prepared_verifying_keys
        .get(&commitment)
        .expect("commitment index");
    assert!(Arc::ptr_eq(registry_record, &prepared.record));
    assert_eq!(prepared.backend_label.as_ref(), backend);
    assert_eq!(prepared.ipa_k, Some(9));
}

#[test]
fn prepared_vk_index_rejects_missing_schedule_duplicates_and_updates_atomically() {
    crate::test_alias::ensure();
    let backend = "halo2/ipa";
    let vk_bytes = minimal_zk1_vk_bytes(7);
    let commitment = CoreHost::hash_vk_bytes(backend, &vk_bytes);
    let mut host = CoreHost::new(fixture_account("alice"));
    let id = VerifyingKeyId::new(backend, "original");
    let original = active_vk_record(
        commitment,
        [0x42; 32],
        backend,
        "halo2/ipa:original",
        "core",
        vk_bytes.clone(),
    );
    host.set_verifying_keys(BTreeMap::from([(id.clone(), original)]))
        .expect("install original verifier key");
    let original_record = Arc::clone(host.verifying_keys.get(&id).expect("original record"));

    let mut missing_schedule = active_vk_record(
        commitment,
        [0x42; 32],
        backend,
        "halo2/ipa:missing-schedule",
        "core",
        vk_bytes.clone(),
    );
    missing_schedule.gas_schedule_id = None;
    assert!(
        host.set_verifying_keys(BTreeMap::from([(
            VerifyingKeyId::new(backend, "missing-schedule"),
            missing_schedule,
        )]))
        .is_err()
    );
    assert!(Arc::ptr_eq(
        host.verifying_keys.get(&id).expect("unchanged record"),
        &original_record
    ));
    assert_eq!(host.prepared_verifying_keys.len(), 1);

    let first = active_vk_record(
        commitment,
        [0x42; 32],
        backend,
        "halo2/ipa:first",
        "core",
        vk_bytes.clone(),
    );
    let second = active_vk_record(
        commitment,
        [0x43; 32],
        backend,
        "halo2/ipa:second",
        "core",
        vk_bytes,
    );
    assert!(
        host.set_verifying_keys(BTreeMap::from([
            (VerifyingKeyId::new(backend, "first"), first),
            (VerifyingKeyId::new(backend, "second"), second),
        ]))
        .is_err()
    );
    assert!(Arc::ptr_eq(
        host.verifying_keys.get(&id).expect("still unchanged"),
        &original_record
    ));
    assert_eq!(host.prepared_verifying_keys.len(), 1);
}

fn vk_rehydration_record(backend: &str, circuit_id: &str) -> VerifyingKeyRecord {
    let bytes = vec![1, 2, 3, 4];
    active_vk_record(
        CoreHost::hash_vk_bytes(backend, &bytes),
        [0x42; 32],
        backend,
        circuit_id,
        "core",
        bytes,
    )
}

fn assert_vk_rehydration_rejected(
    registry_backend: &str,
    registry_name: &str,
    record: VerifyingKeyRecord,
    message: &str,
) -> CoreHost {
    let mut host = CoreHost::new(fixture_account("alice"));
    let registry = BTreeMap::from([(VerifyingKeyId::new(registry_backend, registry_name), record)]);
    assert!(host.set_verifying_keys(registry).is_err(), "{message}");
    host
}

#[test]
fn set_verifying_keys_rejects_malformed_circuit_ids() {
    crate::test_alias::ensure();
    for (label, circuit_id) in [
        ("empty", " "),
        ("uppercase", "halo2/ipa:Transfer"),
        ("control", "halo2/ipa:transfer\nforged"),
        ("zero-width", "halo2/ipa:transfer\u{200B}"),
        ("path-traversal", "halo2/ipa/../transfer"),
        ("dot-segment", "halo2/ipa/./transfer"),
        ("hidden-segment", "halo2/ipa/.transfer"),
        ("slash-colon-adjacent", "halo2/ipa/:transfer"),
        ("colon-slash-adjacent", "halo2/ipa:/transfer"),
        ("dot-colon-adjacent", "halo2/ipa.:transfer"),
        ("colon-dot-adjacent", "halo2/ipa:.transfer"),
        ("backslash", "halo2\\ipa\\transfer"),
    ] {
        assert_vk_rehydration_rejected(
            "halo2/ipa",
            "vk",
            vk_rehydration_record("halo2/ipa", circuit_id),
            &format!("case {label} must reject malformed circuit id {circuit_id:?}"),
        );
    }

    let circuit_id = "a".repeat(iroha_data_model::zk::OPEN_VERIFY_DEFAULT_MAX_CIRCUIT_ID_BYTES + 1);
    assert_vk_rehydration_rejected(
        "halo2/ipa",
        "vk",
        vk_rehydration_record("halo2/ipa", &circuit_id),
        "oversized circuit id must be rejected",
    );
}

#[test]
fn set_verifying_keys_rejects_reserved_privacy_ids_during_state_rehydration() {
    crate::test_alias::ensure();
    let active = PrivacyProtocolIdV1::ZkAcePqAuthorizationV0.canonical_label();
    let retired = PRIVACY_RETIRED_PROTOCOL_LABELS_V1[0];
    for (case, circuit_id) in [("active", active), ("retired", retired)] {
        let host = assert_vk_rehydration_rejected(
            "halo2/ipa",
            "vk",
            vk_rehydration_record("halo2/ipa", circuit_id),
            &format!("{case} privacy circuit id {circuit_id:?} must not rehydrate"),
        );
        assert!(host.verifying_keys.is_empty());
        assert!(host.prepared_verifying_keys.is_empty());
    }
    for (case, circuit_id) in [
        ("leading-whitespace", format!(" {active}")),
        ("trailing-whitespace", format!("{retired} ")),
        ("uppercase", active.to_ascii_uppercase()),
    ] {
        let host = assert_vk_rehydration_rejected(
            "halo2/ipa",
            "vk",
            vk_rehydration_record("halo2/ipa", &circuit_id),
            &format!("{case} non-portable privacy alias {circuit_id:?} must not rehydrate"),
        );
        assert!(host.verifying_keys.is_empty());
        assert!(host.prepared_verifying_keys.is_empty());
    }

    let near_miss = format!("generic-{active}");
    let mut host = CoreHost::new(fixture_account("alice"));
    host.set_verifying_keys(BTreeMap::from([(
        VerifyingKeyId::new("halo2/ipa", "vk"),
        vk_rehydration_record("halo2/ipa", &near_miss),
    )]))
    .expect("portable near-miss circuit id must rehydrate");
    assert_eq!(host.verifying_keys.len(), 1);
    assert_eq!(host.prepared_verifying_keys.len(), 1);
}

#[test]
fn set_verifying_keys_rejects_malformed_registry_ids() {
    crate::test_alias::ensure();
    const OVERSIZED_VERIFYING_KEY_FIELD_BYTES: usize = 257;
    for (label, backend, name) in [
        ("blank-backend", " ", "vk"),
        ("blank-name", "halo2/ipa", " "),
        ("uppercase-backend", "Halo2/ipa", "vk"),
        ("uppercase-name", "halo2/ipa", "Vk"),
        ("control-backend", "halo2/ipa\nforged", "vk"),
        ("control-name", "halo2/ipa", "vk\nforged"),
        ("zero-width-backend", "halo2/ipa\u{200B}", "vk"),
        ("zero-width-name", "halo2/ipa", "vk\u{200B}forged"),
        ("path-traversal-backend", "halo2/ipa/../vk", "vk"),
        ("path-traversal-name", "halo2/ipa", "vk/../forged"),
        ("dot-segment-backend", "halo2/ipa/./vk", "vk"),
        ("dot-segment-name", "halo2/ipa", "vk/./forged"),
        ("hidden-backend", "halo2/.ipa", "vk"),
        ("hidden-name", "halo2/ipa", ".vk"),
        ("slash-colon-backend", "halo2/ipa/:vk", "vk"),
        ("colon-slash-name", "halo2/ipa", "vk:/forged"),
        ("backslash-backend", "halo2\\ipa", "vk"),
        ("backslash-name", "halo2/ipa", "vk\\forged"),
        ("leading-delimiter-name", "halo2/ipa", "-vk"),
        ("trailing-delimiter-name", "halo2/ipa", "vk_"),
        ("backend-double-colon-alias", "halo2/ipa::transfer", "vk"),
    ] {
        assert_vk_rehydration_rejected(
            backend,
            name,
            vk_rehydration_record("halo2/ipa", "halo2/ipa:test-circuit"),
            &format!("case {label} must reject verifier-key registry id {backend:?} / {name:?}"),
        );
    }
    for (label, backend, name) in [
        (
            "oversized-backend",
            "a".repeat(OVERSIZED_VERIFYING_KEY_FIELD_BYTES),
            "vk".to_owned(),
        ),
        (
            "oversized-name",
            "halo2/ipa".to_owned(),
            "a".repeat(OVERSIZED_VERIFYING_KEY_FIELD_BYTES),
        ),
    ] {
        assert_vk_rehydration_rejected(
            &backend,
            &name,
            vk_rehydration_record("halo2/ipa", "halo2/ipa:test-circuit"),
            &format!("case {label} must reject oversized verifier-key registry id"),
        );
    }
}

#[test]
fn set_verifying_keys_rejects_registry_backend_tag_mismatches() {
    crate::test_alias::ensure();
    for (label, registry_backend, record_backend, circuit_id) in [
        (
            "stark-registry-halo2-record",
            "stark/fri",
            "halo2/ipa",
            "halo2/ipa:test-circuit",
        ),
        (
            "halo2-registry-stark-record",
            "halo2/ipa",
            "stark/fri/sha256-goldilocks",
            "stark/fri/sha256-goldilocks:zk-ace",
        ),
    ] {
        assert_vk_rehydration_rejected(
            registry_backend,
            "vk",
            vk_rehydration_record(record_backend, circuit_id),
            &format!("case {label} must reject registry backend tag mismatch"),
        );
    }
}

#[test]
fn set_verifying_keys_rejects_zero_commitment_or_schema_hash() {
    crate::test_alias::ensure();
    for (label, zero_commitment, zero_schema_hash, keyless) in [
        ("keyless-zero-commitment", true, false, true),
        ("stored-key-zero-schema-hash", false, true, false),
        ("keyless-zero-commitment-and-schema-hash", true, true, true),
    ] {
        let mut record = vk_rehydration_record("halo2/ipa", "halo2/ipa:test-circuit");
        if zero_commitment {
            record.commitment = [0; 32];
        }
        if zero_schema_hash {
            record.public_inputs_schema_hash = [0; 32];
        }
        if keyless {
            record.key = None;
        }
        assert_vk_rehydration_rejected(
            "halo2/ipa",
            "vk",
            record,
            &format!("case {label} must reject zero verifier-key binding material"),
        );
    }
}

#[test]
fn set_verifying_keys_rejects_malformed_record_metadata() {
    crate::test_alias::ensure();
    #[derive(Clone, Copy)]
    enum Field {
        Namespace,
        OwnerManifest,
        GasSchedule,
        MetadataUri,
        VkBytesUri,
    }
    let oversized_uri = format!("ipfs://{}", "a".repeat(513));
    let cases = [
        ("blank-namespace", Field::Namespace, " "),
        ("uppercase-namespace", Field::Namespace, "Core"),
        ("control-namespace", Field::Namespace, "core\nforged"),
        ("zero-width-namespace", Field::Namespace, "core\u{200B}"),
        ("traversal-namespace", Field::Namespace, "core/../vk"),
        ("hidden-owner", Field::OwnerManifest, ".core"),
        ("control-owner", Field::OwnerManifest, "core\tforged"),
        ("slash-colon-owner", Field::OwnerManifest, "core/:owner"),
        ("blank-gas-schedule", Field::GasSchedule, " "),
        ("space-gas-schedule", Field::GasSchedule, "sched 0"),
        ("trailing-gas-delimiter", Field::GasSchedule, "sched_0_"),
        ("empty-metadata-uri", Field::MetadataUri, ""),
        ("trimmed-metadata-uri", Field::MetadataUri, " ipfs://vk"),
        ("empty-ipfs-metadata-uri", Field::MetadataUri, "ipfs://"),
        (
            "traversal-metadata-uri",
            Field::MetadataUri,
            "ipfs://vk/../admin",
        ),
        (
            "repeated-slash-metadata-uri",
            Field::MetadataUri,
            "ipfs://vk//admin",
        ),
        (
            "credentialed-metadata-uri",
            Field::MetadataUri,
            "https://user@example.com/vk",
        ),
        (
            "query-metadata-uri",
            Field::MetadataUri,
            "ipfs://vk?token=secret",
        ),
        (
            "fragment-metadata-uri",
            Field::MetadataUri,
            "ipfs://vk#section",
        ),
        (
            "zero-width-metadata-uri",
            Field::MetadataUri,
            "ipfs://vk\u{200B}",
        ),
        (
            "backslash-metadata-uri",
            Field::MetadataUri,
            "ipfs://vk\\admin",
        ),
        ("empty-cid-vk-bytes-uri", Field::VkBytesUri, "cid:"),
        (
            "traversal-vk-bytes-uri",
            Field::VkBytesUri,
            "cid:vk/../bytes",
        ),
        (
            "query-vk-bytes-uri",
            Field::VkBytesUri,
            "cid:vk?token=secret",
        ),
        (
            "oversized-metadata-uri",
            Field::MetadataUri,
            oversized_uri.as_str(),
        ),
    ];
    for (label, field, value) in cases {
        let mut record = vk_rehydration_record("halo2/ipa", "halo2/ipa:test-circuit");
        match field {
            Field::Namespace => record.namespace = value.to_owned(),
            Field::OwnerManifest => record.owner_manifest_id = Some(value.to_owned()),
            Field::GasSchedule => record.gas_schedule_id = Some(value.to_owned()),
            Field::MetadataUri => record.metadata_uri_cid = Some(value.to_owned()),
            Field::VkBytesUri => record.vk_bytes_cid = Some(value.to_owned()),
        }
        assert_vk_rehydration_rejected(
            "halo2/ipa",
            "vk",
            record,
            &format!("case {label} must reject malformed verifier-key metadata {value:?}"),
        );
    }
    for (label, activation_height, withdraw_height) in [
        ("same-height-window", Some(10), Some(10)),
        ("inverted-window", Some(10), Some(9)),
    ] {
        let mut record = vk_rehydration_record("halo2/ipa", "halo2/ipa:test-circuit");
        record.activation_height = activation_height;
        record.withdraw_height = withdraw_height;
        assert_vk_rehydration_rejected(
            "halo2/ipa",
            "vk",
            record,
            &format!("case {label} must reject invalid verifier-key activation window"),
        );
    }
}

#[test]
fn set_verifying_keys_rejects_trusted_setup_backend_labels() {
    crate::test_alias::ensure();
    for backend in [
        "halo2/kzg",
        "halo2/ipa:KZG",
        "halo2/ipa: KZG",
        "halo2/bn254",
        "groth16/bn254",
    ] {
        assert_vk_rehydration_rejected(
            backend,
            "vk",
            vk_rehydration_record(backend, "halo2/ipa:test-circuit"),
            &format!("case {backend} must be rejected"),
        );
    }
}

#[test]
fn set_verifying_keys_rejects_developer_only_backend_labels() {
    crate::test_alias::ensure();
    for backend in [
        "debug/halo2/ipa",
        "halo2/debug",
        "halo2/mock",
        "halo2/ipa:Mock-Proof",
        "stark/fri/debug",
        "stark/fri/Debug",
        "stark/fri/mock",
    ] {
        assert_vk_rehydration_rejected(
            backend,
            "vk",
            vk_rehydration_record(backend, &format!("{backend}:test-circuit")),
            &format!("case {backend} must be rejected"),
        );
    }
}

#[test]
fn set_verifying_keys_rejects_protocol_names_as_backend_labels() {
    crate::test_alias::ensure();
    for backend in [
        "halo2/ipa/orchard",
        "halo2/ipa:zcash-orchard",
        "stark/fri/miden",
        "stark/fri/pq-masp-stark-fri",
        "anonymous-pgc",
        "verange",
        "zk-ams",
        "zk-x509",
        "sis-hints-anoncred-pq-v0",
        "sis-with-hints",
    ] {
        assert_vk_rehydration_rejected(
            backend,
            "vk",
            vk_rehydration_record(backend, &format!("{backend}:test-circuit")),
            &format!("case {backend} must be rejected"),
        );
    }
}
