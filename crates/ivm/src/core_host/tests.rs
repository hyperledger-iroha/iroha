use super::*;
use crate::{IVM, encoding, instruction, syscalls};
use ivm_abi::metadata::{
    EmbeddedContractInterfaceV1, EmbeddedEntrypointDescriptor, EmbeddedStateDescriptor,
    EmbeddedStateType, LITERAL_SECTION_MAGIC, ProgramMetadata,
};

fn state_interface(name: &str, ty: EmbeddedStateType) -> EmbeddedContractInterfaceV1 {
    EmbeddedContractInterfaceV1 {
        seiyaku_name: "StateMapHostFixture".to_owned(),
        compiler_fingerprint: "ivm-core-host-tests".to_owned(),
        abi_hash: crate::syscalls::compute_abi_hash(crate::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![EmbeddedEntrypointDescriptor {
            name: "inspect".to_owned(),
            kind: iroha_data_model::smart_contract::manifest::EntryPointKind::View,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: None,
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
            entry_pc: 0,
        }],
        states: vec![EmbeddedStateDescriptor {
            name: name.to_owned(),
            ty,
        }],
        error_codes: Vec::new(),
    }
}

fn state_map_interface(name: &str, key: EmbeddedStateType) -> EmbeddedContractInterfaceV1 {
    state_interface(
        name,
        EmbeddedStateType::StateMap {
            key: Box::new(key),
            value: Box::new(EmbeddedStateType::Bytes),
        },
    )
}

fn load_state_map_schema(vm: &mut IVM, name: &str, key: EmbeddedStateType) {
    let mut artifact = ProgramMetadata::default().encode();
    artifact.extend_from_slice(&state_map_interface(name, key).encode_section());
    artifact.extend_from_slice(&encoding::wide::encode_halt().to_le_bytes());
    vm.load_program(&artifact)
        .expect("load StateMap CNTR schema");
}

fn assemble_state_map_program(words: &[u32], name: &str, key: EmbeddedStateType) -> Vec<u8> {
    let mut artifact = ProgramMetadata::default().encode();
    artifact.extend_from_slice(&state_map_interface(name, key).encode_section());
    for word in words {
        artifact.extend_from_slice(&word.to_le_bytes());
    }
    artifact
}

fn build_typed_map_path(
    vm: &mut IVM,
    host: &mut CoreHost,
    base: &str,
    key: &[u8],
) -> Result<StatePath, VMError> {
    let base: Name = base.parse().expect("valid test map base");
    let base_pointer = vm.alloc_host_tlv(&make_pointer_tlv(
        PointerType::Name,
        &norito::to_bytes(&base).expect("encode test map base"),
    ))?;
    let key_pointer = vm.alloc_host_tlv(&make_pointer_tlv(PointerType::NoritoBytes, key))?;
    vm.set_register(10, base_pointer);
    vm.set_register(11, key_pointer);
    host.syscall(syscalls::SYSCALL_BUILD_PATH_KEY_NORITO, vm)?;
    let output = vm.validate_tlv(vm.register(10))?;
    norito::decode_from_bytes(output.payload).map_err(|_| VMError::DecodeError)
}

fn decode_typed_map_page_key(
    vm: &mut IVM,
    host: &mut CoreHost,
    base: &str,
    key: &[u8],
) -> Result<Vec<u8>, VMError> {
    let base: Name = base.parse().expect("valid test map base");
    let path = crate::host::canonical_state_map_path(&base, key)?;
    let page = norito::to_bytes(&vec![path]).expect("encode test map page");
    let page_pointer = vm.alloc_host_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &page))?;
    let base_pointer = vm.alloc_host_tlv(&make_pointer_tlv(
        PointerType::Name,
        &norito::to_bytes(&base).expect("encode test map base"),
    ))?;
    vm.set_register(10, page_pointer);
    vm.set_register(11, base_pointer);
    vm.set_register(12, 0);
    host.syscall(syscalls::SYSCALL_STATE_MAP_KEY_AT, vm)?;
    Ok(vm.validate_tlv(vm.register(10))?.payload.to_vec())
}

fn set_raw_state_path(
    vm: &mut IVM,
    host: &mut CoreHost,
    path: &StatePath,
    value: &[u8],
) -> Result<u64, VMError> {
    let path_pointer = vm.alloc_host_tlv(&make_pointer_tlv(
        PointerType::NoritoBytes,
        &norito::to_bytes(path).expect("encode raw state path"),
    ))?;
    let value_pointer = vm.alloc_host_tlv(&make_pointer_tlv(PointerType::NoritoBytes, value))?;
    vm.set_register(10, path_pointer);
    vm.set_register(11, value_pointer);
    host.syscall(syscalls::SYSCALL_STATE_SET, vm)
}

fn state_value_record(
    ty: &EmbeddedStateType,
    atoms: Vec<ivm_abi::state_value::StateValueAtomV1>,
) -> Vec<u8> {
    let schema = crate::state_value_runtime::schema_for_embedded_state_type(ty)
        .expect("valid embedded state type");
    let schema_payload = norito::to_bytes(&schema).expect("encode state-value schema");
    let record = ivm_abi::state_value::StateValueRecordV1 {
        schema_hash: ivm_abi::state_value::state_value_schema_hash_v1(&schema_payload),
        atoms,
    };
    norito::to_bytes(&record).expect("encode state-value record")
}

fn bytes_state_value_record(value: &[u8]) -> Vec<u8> {
    state_value_record(
        &EmbeddedStateType::Bytes,
        vec![ivm_abi::state_value::StateValueAtomV1::Pointer(
            make_pointer_tlv(PointerType::Blob, value),
        )],
    )
}

fn int_state_value_record(value: i128) -> Vec<u8> {
    let envelope =
        crate::numeric_tlv::encode_int(&iroha_primitives::bigint::BigInt::from_i128(value))
            .expect("encode integer state leaf");
    state_value_record(
        &EmbeddedStateType::Int,
        vec![ivm_abi::state_value::StateValueAtomV1::Pointer(envelope)],
    )
}

fn alloc_state_path(vm: &mut IVM, path: impl AsRef<str>) -> u64 {
    let path: StatePath = path.as_ref().parse().expect("canonical state path");
    vm.alloc_host_tlv(&make_pointer_tlv(
        PointerType::NoritoBytes,
        &norito::to_bytes(&path).expect("encode state path"),
    ))
    .expect("allocate state path")
}

fn alloc_state_value(vm: &mut IVM, value: &[u8]) -> u64 {
    vm.alloc_host_tlv(&make_pointer_tlv(PointerType::NoritoBytes, value))
        .expect("allocate state value")
}

fn assemble_program(words: &[u32]) -> Vec<u8> {
    let mut code = Vec::with_capacity(words.len() * 4);
    for word in words {
        code.extend_from_slice(&word.to_le_bytes());
    }
    let mut program = ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: 0,
        vector_length: 0,
        max_cycles: 0,
        abi_version: 1,
    }
    .encode();
    program.extend_from_slice(&code);
    program
}

fn assemble_state_runtime_program(
    words: &[u32],
    name: &str,
    ty: EmbeddedStateType,
    write: bool,
) -> Vec<u8> {
    let access_key = if matches!(&ty, EmbeddedStateType::StateMap { .. }) {
        format!("state:{name}[*]")
    } else {
        format!("state:{name}")
    };
    let mut interface = state_interface(name, ty);
    let entrypoint = interface
        .entrypoints
        .first_mut()
        .expect("state fixture has one entrypoint");
    if write {
        entrypoint.kind = iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage;
        entrypoint.permission = Some("Execute".to_owned());
        entrypoint.write_keys.push(access_key);
    } else {
        entrypoint.read_keys.push(access_key);
    }
    let mut program = ProgramMetadata::default().encode();
    program.extend_from_slice(&interface.encode_section());
    for word in words {
        program.extend_from_slice(&word.to_le_bytes());
    }
    program
}

fn assemble_state_map_read_program(words: &[u32], name: &str) -> Vec<u8> {
    assemble_state_runtime_program(
        words,
        name,
        EmbeddedStateType::StateMap {
            key: Box::new(EmbeddedStateType::Bytes),
            value: Box::new(EmbeddedStateType::Bytes),
        },
        false,
    )
}

fn assemble_state_value_read_program(words: &[u32], name: &str) -> Vec<u8> {
    assemble_state_runtime_program(words, name, EmbeddedStateType::Bytes, false)
}

fn assemble_state_value_write_program(words: &[u32], name: &str) -> Vec<u8> {
    assemble_state_runtime_program(words, name, EmbeddedStateType::Bytes, true)
}

fn assemble_program_with_literals(literals: &[&[u8]]) -> (Vec<u8>, Vec<u64>) {
    let mut code = Vec::new();
    code.extend_from_slice(&encoding::wide::encode_halt().to_le_bytes());
    let mut program = ProgramMetadata::default().encode();
    let offsets_len = literals.len().saturating_mul(core::mem::size_of::<u64>());
    let data_start = 16_usize.saturating_add(offsets_len);
    let data_len = literals.iter().map(|literal| literal.len()).sum::<usize>();
    let mut offsets = Vec::with_capacity(literals.len());
    let mut data = Vec::with_capacity(data_len);
    let mut cursor = u64::try_from(data_start).expect("literal table offset fits u64");
    for literal in literals {
        offsets.push(cursor);
        data.extend_from_slice(literal);
        cursor =
            cursor.saturating_add(u64::try_from(literal.len()).expect("literal length fits u64"));
    }
    let post_pad = (4 - ((16 + offsets_len + data.len()) % 4)) % 4;
    program.extend_from_slice(&LITERAL_SECTION_MAGIC);
    program.extend_from_slice(
        &u32::try_from(literals.len())
            .expect("literal count fits u32")
            .to_le_bytes(),
    );
    program.extend_from_slice(
        &u32::try_from(post_pad)
            .expect("literal padding fits u32")
            .to_le_bytes(),
    );
    program.extend_from_slice(
        &u32::try_from(data.len())
            .expect("literal bytes fit u32")
            .to_le_bytes(),
    );
    for offset in &offsets {
        program.extend_from_slice(&offset.to_le_bytes());
    }
    program.extend_from_slice(&data);
    program.extend(std::iter::repeat_n(0_u8, post_pad));
    program.extend_from_slice(&code);
    (program, offsets)
}

fn make_pointer_tlv(pointer_type: PointerType, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(7 + payload.len() + iroha_crypto::Hash::LENGTH);
    v.extend_from_slice(&(pointer_type as u16).to_be_bytes());
    v.push(1);
    v.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    v.extend_from_slice(payload);
    let hash: [u8; iroha_crypto::Hash::LENGTH] = iroha_crypto::Hash::new(payload).into();
    v.extend_from_slice(&hash);
    v
}

fn make_tlv(payload: &[u8]) -> Vec<u8> {
    make_pointer_tlv(PointerType::NoritoBytes, payload)
}

fn make_numeric_tlv(value: Numeric) -> Vec<u8> {
    let payload = norito::to_bytes(&value).expect("encode numeric");
    make_pointer_tlv(PointerType::NoritoBytes, &payload)
}

fn make_amount_tlv(value: Quantity) -> Vec<u8> {
    crate::numeric_tlv::encode_quantity(&value).expect("encode quantity pointer envelope")
}

#[test]
fn core_host_expect_tlv_enforces_pointer_policy() {
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&assemble_program(&[encoding::wide::encode_halt()]))
        .expect("load program");
    let ptr = vm
        .alloc_input_tlv(&make_tlv(b"payload"))
        .expect("alloc payload tlv");
    vm.set_register(10, ptr);

    let _guard = crate::pointer_abi::PointerPolicyGuard::install(crate::SyscallPolicy::AbiV1, 2);
    let err = CoreHost::expect_tlv(&vm, 10, PointerType::NoritoBytes).unwrap_err();
    assert!(matches!(
        err,
        VMError::AbiTypeNotAllowed { abi: 2, type_id }
            if type_id == PointerType::NoritoBytes as u16
    ));
}

#[test]
fn core_host_amount_arguments_require_canonical_quantity_pointer() {
    let mut vm = IVM::new(u64::MAX);
    let canonical = "1.25".parse::<Quantity>().expect("canonical quantity");
    let canonical_ptr = vm
        .alloc_input_tlv(&make_amount_tlv(canonical.clone()))
        .expect("allocate canonical quantity");
    vm.set_register(13, canonical_ptr);
    assert_eq!(CoreHost::expect_amount(&vm, 13), Ok(()));

    let legacy_ptr = vm
        .alloc_input_tlv(&make_numeric_tlv(canonical.into_numeric()))
        .expect("allocate legacy Numeric pointer");
    vm.set_register(13, legacy_ptr);
    assert_eq!(
        CoreHost::expect_amount(&vm, 13),
        Err(VMError::NoritoInvalid)
    );

    let malformed_payload =
        norito::to_bytes(&Numeric::new(1_250_u32, 3)).expect("encode malformed quantity");
    let noncanonical_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Quantity, &malformed_payload))
        .expect("allocate malformed quantity");
    vm.set_register(13, noncanonical_ptr);
    assert_eq!(CoreHost::expect_amount(&vm, 13), Err(VMError::DecodeError));
}

#[test]
fn core_host_decoder_enforces_pointer_policy() {
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&assemble_program(&[encoding::wide::encode_halt()]))
        .expect("load program");
    let ptr = vm
        .alloc_input_tlv(&make_tlv(b"payload"))
        .expect("alloc payload tlv");
    let host = CoreHost::new();

    let _guard = crate::pointer_abi::PointerPolicyGuard::install(crate::SyscallPolicy::AbiV1, 2);
    let err = host
        .decode_tlv(&vm, ptr, PointerType::NoritoBytes)
        .unwrap_err();
    assert!(matches!(
        err,
        VMError::AbiTypeNotAllowed { abi: 2, type_id }
            if type_id == PointerType::NoritoBytes as u16
    ));
}

#[test]
fn durable_state_accepts_validated_public_heap_tlvs() {
    let mut vm = IVM::new(u64::MAX);
    let mut host = CoreHost::new();
    let path = StatePath::from_str("heap_state").expect("valid state path");
    let path_payload = norito::to_bytes(&path).expect("encode state path");
    let path_envelope = make_pointer_tlv(PointerType::NoritoBytes, &path_payload);
    let path_pointer = vm
        .alloc_heap(path_envelope.len() as u64)
        .expect("allocate path envelope");
    vm.store_bytes(path_pointer, &path_envelope)
        .expect("store path envelope");

    let value_payload = norito::to_bytes(&17_i64).expect("encode state value");
    let value_envelope = make_pointer_tlv(PointerType::NoritoBytes, &value_payload);
    let value_pointer = vm
        .alloc_heap(value_envelope.len() as u64)
        .expect("allocate value envelope");
    vm.store_bytes(value_pointer, &value_envelope)
        .expect("store value envelope");
    vm.set_register(10, path_pointer);
    vm.set_register(11, value_pointer);

    host.syscall(syscalls::SYSCALL_STATE_SET, &mut vm)
        .expect("set state from public heap TLVs");
    assert_eq!(
        host.state_bytes(path.as_ref()).as_deref(),
        Some(value_payload.as_slice())
    );
}

#[test]
fn state_keys_syscall_returns_sorted_prefix_page() {
    let mut host = CoreHost::new();
    host.insert_state_value("orders/2", b"two");
    host.insert_state_value("orders/1", b"one");
    host.insert_state_value("accounts/1", b"account");
    let mut vm = IVM::new(u64::MAX);
    let prefix: StatePath = "orders".parse().expect("state prefix");
    let prefix_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(
            PointerType::NoritoBytes,
            &norito::to_bytes(&prefix).expect("encode prefix"),
        ))
        .expect("alloc prefix");

    vm.set_register(10, prefix_ptr);
    vm.set_register(11, 1);
    vm.set_register(12, 1);
    let gas = host
        .syscall(syscalls::SYSCALL_STATE_KEYS, &mut vm)
        .expect("STATE_KEYS");

    assert!(gas > 0);
    assert_eq!(vm.register(11), 2);
    assert_eq!(vm.register(12), 1);
    let tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("state keys tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let keys: Vec<StatePath> = norito::decode_from_bytes(tlv.payload).expect("decode keys");
    assert_eq!(
        keys,
        vec!["orders/2".parse::<StatePath>().expect("second key")]
    );

    vm.set_register(10, prefix_ptr);
    vm.set_register(11, 0);
    vm.set_register(12, 0);
    host.syscall(syscalls::SYSCALL_STATE_KEYS, &mut vm)
        .expect("zero-sized state page");
    assert_eq!(vm.register(12), 0);
    let empty_page = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("empty state keys page");
    assert!(
        norito::decode_from_bytes::<Vec<StatePath>>(empty_page.payload)
            .expect("decode empty page")
            .is_empty()
    );

    vm.set_register(10, prefix_ptr);
    vm.set_register(11, 0);
    vm.set_register(12, syscalls::STATE_KEYS_MAX_ITEMS + 1);
    assert!(matches!(
        host.syscall(syscalls::SYSCALL_STATE_KEYS, &mut vm),
        Err(VMError::NoritoInvalid)
    ));

    let key: StatePath = "orders/2".parse().expect("state key");
    let key_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(
            PointerType::NoritoBytes,
            &norito::to_bytes(&key).expect("encode key"),
        ))
        .expect("alloc key");

    vm.set_register(10, key_ptr);
    host.syscall(syscalls::SYSCALL_STATE_HAS, &mut vm)
        .expect("STATE_HAS");
    assert_eq!(vm.register(10), 1);

    vm.set_register(10, key_ptr);
    host.syscall(syscalls::SYSCALL_STATE_LEN, &mut vm)
        .expect("STATE_LEN");
    assert_eq!(vm.register(10), 3);
    assert_eq!(vm.register(11), 1);

    vm.set_register(10, prefix_ptr);
    let count_gas = STATE_QUERY_GAS_BASE
        + u64::try_from(crate::host::state_path_payload_len(&prefix).expect("path len"))
            .expect("path length fits")
        + u64::try_from(1 + "orders/1".len() + 1 + "orders/2".len()).expect("scan length fits");
    assert_eq!(
        host.syscall(syscalls::SYSCALL_STATE_COUNT, &mut vm),
        Ok(count_gas)
    );
    assert_eq!(vm.register(10), 2);
}

#[test]
fn state_map_key_at_decodes_canonical_hex_and_returns_null_past_page() {
    let mut host = CoreHost::new();
    let mut vm = IVM::new(u64::MAX);
    load_state_map_schema(&mut vm, "orders", EmbeddedStateType::Int);
    let base: Name = "orders".parse().expect("map base");
    let key = crate::numeric_tlv::encode_int(&iroha_primitives::bigint::BigInt::from_i128(-7))
        .expect("encode canonical int key");
    let path = crate::host::canonical_state_map_path(&base, &key).expect("canonical path");
    let page = norito::to_bytes(&vec![path]).expect("encode state key page");
    let page_ptr = vm
        .alloc_host_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &page))
        .expect("allocate page");
    let base_ptr = vm
        .alloc_host_tlv(&make_pointer_tlv(
            PointerType::Name,
            &norito::to_bytes(&base).expect("encode base"),
        ))
        .expect("allocate base");

    vm.set_register(10, page_ptr);
    vm.set_register(11, base_ptr);
    vm.set_register(12, 0);
    host.syscall(syscalls::SYSCALL_STATE_MAP_KEY_AT, &mut vm)
        .expect("decode first key");
    let output = vm.validate_tlv(vm.register(10)).expect("key output");
    assert_eq!(output.payload, key);

    vm.set_register(10, page_ptr);
    vm.set_register(11, base_ptr);
    vm.set_register(12, 1);
    host.syscall(syscalls::SYSCALL_STATE_MAP_KEY_AT, &mut vm)
        .expect("past-end lookup");
    assert_eq!(vm.register(10), 0);
}

#[test]
fn state_map_key_at_prepare_is_length_only_and_execution_fails_closed() {
    let host = CoreHost::new();
    let mut vm = IVM::new(u64::MAX);
    load_state_map_schema(&mut vm, "orders", EmbeddedStateType::Bytes);
    let malformed_page = vm
        .alloc_host_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &[0xff]))
        .expect("allocate malformed page");
    let base: Name = "orders".parse().expect("map base");
    let base_ptr = vm
        .alloc_host_tlv(&make_pointer_tlv(
            PointerType::Name,
            &norito::to_bytes(&base).expect("encode base"),
        ))
        .expect("allocate base");
    vm.set_register(10, malformed_page);
    vm.set_register(11, base_ptr);
    vm.set_register(12, 0);

    assert!(
        host.prepare_syscall(syscalls::SYSCALL_STATE_MAP_KEY_AT, &vm)
            .is_ok(),
        "prepare must not decode the guest page"
    );
    let mut execution_host = host.clone();
    assert!(matches!(
        execution_host.syscall(syscalls::SYSCALL_STATE_MAP_KEY_AT, &mut vm),
        Err(VMError::DecodeError)
    ));
}

#[test]
fn state_map_key_at_rejects_oversized_page_before_decoding() {
    let host = CoreHost::new();
    let mut vm = IVM::new(u64::MAX);
    load_state_map_schema(&mut vm, "orders", EmbeddedStateType::Bytes);
    let mut oversized = Vec::with_capacity(7);
    oversized.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
    oversized.push(1);
    oversized.extend_from_slice(
        &u32::try_from(syscalls::STATE_MAP_MAX_PAGE_BYTES + 1)
            .expect("state map page bound fits u32")
            .to_be_bytes(),
    );
    let page_ptr = vm
        .alloc_input_tlv(&oversized)
        .expect("allocate forged oversized page header");
    let base: Name = "orders".parse().expect("map base");
    let base_ptr = vm
        .alloc_host_tlv(&make_pointer_tlv(
            PointerType::Name,
            &norito::to_bytes(&base).expect("encode base"),
        ))
        .expect("allocate base");
    vm.set_register(10, page_ptr);
    vm.set_register(11, base_ptr);
    vm.set_register(12, 0);

    assert!(matches!(
        host.prepare_syscall(syscalls::SYSCALL_STATE_MAP_KEY_AT, &vm),
        Err(VMError::NoritoInvalid)
    ));
}

#[test]
fn state_map_numeric_key_ingress_rejects_missing_schema_and_invalid_frames() {
    use crate::numeric::PointerAbiFaultV1;
    use iroha_primitives::{bigint::BigInt, numeric::Numeric, numeric_abi::IntValueV1};

    let canonical_int =
        crate::numeric_tlv::encode_int(&BigInt::one()).expect("encode canonical integer key");
    let mut schemaless_vm = IVM::new(u64::MAX);
    assert_eq!(
        build_typed_map_path(
            &mut schemaless_vm,
            &mut CoreHost::new(),
            "values",
            &canonical_int,
        ),
        Err(VMError::NoritoInvalid),
        "schema-bound key helpers must fail closed without CNTR metadata"
    );

    let mut vm = IVM::new(u64::MAX);
    load_state_map_schema(&mut vm, "values", EmbeddedStateType::Int);
    let mut host = CoreHost::new();

    assert!(matches!(
        build_typed_map_path(&mut vm, &mut host, "values", &[0x11]),
        Err(VMError::PointerAbiFault(
            PointerAbiFaultV1::TruncatedEnvelope
        ))
    ));
    assert!(matches!(
        decode_typed_map_page_key(&mut vm, &mut host, "values", &[0x11]),
        Err(VMError::PointerAbiFault(
            PointerAbiFaultV1::TruncatedEnvelope
        ))
    ));

    let decimal = crate::numeric_tlv::encode_decimal(&Numeric::one())
        .expect("encode cross-typed decimal key");
    assert_eq!(
        build_typed_map_path(&mut vm, &mut host, "values", &decimal),
        Err(VMError::PointerAbiFault(PointerAbiFaultV1::WrongType))
    );
    assert_eq!(
        decode_typed_map_page_key(&mut vm, &mut host, "values", &decimal),
        Err(VMError::PointerAbiFault(PointerAbiFaultV1::WrongType)),
        "iteration must not surface a cross-typed persisted key"
    );

    let mut noncanonical_body = Vec::new();
    noncanonical_body.extend_from_slice(&1_u32.to_le_bytes());
    noncanonical_body.push(0);
    let noncanonical_frame =
        norito::core::frame_bare_with_header_flags::<IntValueV1>(&noncanonical_body, 0)
            .expect("build structurally valid noncanonical integer frame");
    let noncanonical = make_pointer_tlv(PointerType::Int, &noncanonical_frame);
    assert_eq!(
        build_typed_map_path(&mut vm, &mut host, "values", &noncanonical),
        Err(VMError::PointerAbiFault(PointerAbiFaultV1::NonCanonical))
    );
    assert_eq!(
        decode_typed_map_page_key(&mut vm, &mut host, "values", &noncanonical),
        Err(VMError::PointerAbiFault(PointerAbiFaultV1::NonCanonical)),
        "iteration must not surface a noncanonical persisted key"
    );

    let base: Name = "values".parse().expect("map base");
    let canonical_zero =
        crate::numeric_tlv::encode_int(&BigInt::zero()).expect("encode canonical zero key");
    let canonical_path = crate::host::canonical_state_map_path(&base, &canonical_zero)
        .expect("build canonical zero path");
    let canonical_value = bytes_state_value_record(b"canonical");
    set_raw_state_path(&mut vm, &mut host, &canonical_path, &canonical_value)
        .expect("direct STATE_SET accepts the canonical typed path");
    let noncanonical_path = crate::host::canonical_state_map_path(&base, &noncanonical)
        .expect("build adversarial alternate path bytes");
    assert_eq!(
        set_raw_state_path(&mut vm, &mut host, &noncanonical_path, b"alternate"),
        Err(VMError::PointerAbiFault(PointerAbiFaultV1::NonCanonical)),
        "direct raw STATE_SET must not bypass typed map-key validation"
    );
    assert_eq!(host.state_paths(), vec![canonical_path.to_string()]);
}

#[test]
fn state_map_nonnumeric_keys_remain_schema_bound_and_canonical() {
    let blob_key = make_pointer_tlv(PointerType::Blob, b"opaque bytes");
    let mut bytes_vm = IVM::new(u64::MAX);
    load_state_map_schema(&mut bytes_vm, "values", EmbeddedStateType::Bytes);
    let bytes_path = build_typed_map_path(&mut bytes_vm, &mut CoreHost::new(), "values", &blob_key)
        .expect("canonical bytes key remains valid");
    assert_eq!(
        bytes_path.as_ref(),
        format!("values/{}", hex::encode(&blob_key))
    );

    let name: Name = "alice".parse().expect("name key");
    let name_key = make_pointer_tlv(
        PointerType::Name,
        &norito::to_bytes(&name).expect("encode name key"),
    );
    let mut name_vm = IVM::new(u64::MAX);
    load_state_map_schema(&mut name_vm, "values", EmbeddedStateType::Name);
    build_typed_map_path(&mut name_vm, &mut CoreHost::new(), "values", &name_key)
        .expect("canonical typed Name key remains valid");

    assert_eq!(
        build_typed_map_path(&mut name_vm, &mut CoreHost::new(), "values", &blob_key,),
        Err(VMError::NoritoInvalid),
        "pointer-compatible bytes cannot cross a declared key type"
    );
}

#[test]
fn typed_state_operations_reject_map_bases_and_wrong_value_schemas_atomically() {
    let mut vm = IVM::new(u64::MAX);
    load_state_map_schema(&mut vm, "values", EmbeddedStateType::Int);
    let mut host = CoreHost::new();
    let base: Name = "values".parse().expect("map base");
    let valid_value = bytes_state_value_record(b"stable");

    for syscall in [
        syscalls::SYSCALL_STATE_GET,
        syscalls::SYSCALL_STATE_DEL,
        syscalls::SYSCALL_STATE_HAS,
        syscalls::SYSCALL_STATE_LEN,
    ] {
        let path_ptr = alloc_state_path(&mut vm, &base);
        vm.set_register(10, path_ptr);
        assert_eq!(
            host.syscall(syscall, &mut vm),
            Err(VMError::NoritoInvalid),
            "value syscall {syscall:#x} must reject a bare StateMap base"
        );
        assert_eq!(vm.register(10), path_ptr, "failure must publish no output");
    }
    let path_ptr = alloc_state_path(&mut vm, &base);
    let value_ptr = alloc_state_value(&mut vm, &valid_value);
    vm.set_register(10, path_ptr);
    vm.set_register(11, value_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_STATE_SET, &mut vm),
        Err(VMError::NoritoInvalid),
        "STATE_SET must not conflate a map collection with one map value"
    );
    assert!(host.state_paths().is_empty());

    for syscall in [syscalls::SYSCALL_STATE_KEYS, syscalls::SYSCALL_STATE_COUNT] {
        let path_ptr = alloc_state_path(&mut vm, &base);
        vm.set_register(10, path_ptr);
        vm.set_register(11, 0);
        vm.set_register(12, 0);
        host.syscall(syscall, &mut vm)
            .unwrap_or_else(|error| panic!("scan syscall {syscall:#x} rejected map base: {error}"));
    }

    let key = crate::numeric_tlv::encode_int(&iroha_primitives::bigint::BigInt::zero())
        .expect("encode canonical map key");
    let path = crate::host::canonical_state_map_path(&base, &key).expect("map child path");
    set_raw_state_path(&mut vm, &mut host, &path, &valid_value).expect("canonical typed map value");
    assert_eq!(host.state_bytes(path.as_ref()), Some(valid_value.clone()));

    let wrong_schema = int_state_value_record(7);
    assert!(matches!(
        set_raw_state_path(&mut vm, &mut host, &path, &wrong_schema),
        Err(VMError::DecodeError | VMError::NoritoInvalid)
    ));

    let mut wrong_hash: ivm_abi::state_value::StateValueRecordV1 =
        norito::decode_from_bytes(&valid_value).expect("decode valid state record");
    wrong_hash.schema_hash[0] ^= 0x80;
    let wrong_hash = norito::to_bytes(&wrong_hash).expect("encode wrong-hash record");
    assert!(matches!(
        set_raw_state_path(&mut vm, &mut host, &path, &wrong_hash),
        Err(VMError::DecodeError | VMError::NoritoInvalid)
    ));

    let wrong_pointer = state_value_record(
        &EmbeddedStateType::Bytes,
        vec![ivm_abi::state_value::StateValueAtomV1::Pointer(
            crate::numeric_tlv::encode_int(&iroha_primitives::bigint::BigInt::one())
                .expect("encode wrong nominal pointer"),
        )],
    );
    for malformed in [wrong_pointer.as_slice(), &[0xff][..]] {
        assert!(matches!(
            set_raw_state_path(&mut vm, &mut host, &path, malformed),
            Err(VMError::DecodeError | VMError::NoritoInvalid)
        ));
    }
    assert_eq!(
        host.state_bytes(path.as_ref()),
        Some(valid_value),
        "every rejected write must leave the prior typed value unchanged"
    );
}

#[test]
fn typed_state_get_rejects_preexisting_untyped_bytes_without_publication() {
    let mut vm = IVM::new(u64::MAX);
    let mut host = CoreHost::new();
    let base: Name = "values".parse().expect("map base");
    let key = crate::numeric_tlv::encode_int(&iroha_primitives::bigint::BigInt::one())
        .expect("encode canonical map key");
    let path = crate::host::canonical_state_map_path(&base, &key).expect("map child path");

    host.insert_state_value(path.as_ref(), b"preexisting-untyped");
    load_state_map_schema(&mut vm, base.as_ref(), EmbeddedStateType::Int);
    let path_ptr = alloc_state_path(&mut vm, &path);
    vm.set_register(10, path_ptr);

    assert!(matches!(
        host.syscall(syscalls::SYSCALL_STATE_GET, &mut vm),
        Err(VMError::DecodeError | VMError::NoritoInvalid)
    ));
    assert_eq!(
        vm.register(10),
        path_ptr,
        "invalid state must not be published"
    );
    assert_eq!(
        host.state_bytes(path.as_ref()).as_deref(),
        Some(b"preexisting-untyped".as_slice()),
        "a failed read is side-effect free"
    );
}

#[test]
fn empty_state_keys_limit_sixty_four_fits_default_gas() {
    let mut host = CoreHost::new();
    let mut vm = IVM::new(1_000_000);
    let prefix: StatePath = "empty".parse().expect("prefix");
    let prefix_payload = norito::to_bytes(&prefix).expect("encode prefix");
    let prefix_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &prefix_payload))
        .expect("allocate prefix");
    vm.load_program(&assemble_state_map_read_program(
        &[
            encoding::wide::encode_syscallx(syscalls::SYSCALL_STATE_KEYS),
            encoding::wide::encode_halt(),
        ],
        prefix.as_ref(),
    ))
    .expect("load program");
    vm.set_register(10, prefix_ptr);
    vm.set_register(11, 0);
    vm.set_register(12, syscalls::STATE_KEYS_MAX_ITEMS);
    assert!(
        host.prepare_syscall(syscalls::SYSCALL_STATE_KEYS, &vm)
            .is_ok(),
        "the empty-page minimum must fit the V1 default"
    );

    vm.run_with_host(&mut host)
        .expect("empty 64-item page under default gas");
    assert_eq!(vm.register(11), 0);
    assert_eq!(vm.register(12), 0);
    let page = vm.validate_tlv(vm.register(10)).expect("page TLV");
    assert!(
        norito::decode_from_bytes::<Vec<StatePath>>(page.payload)
            .expect("decode empty page")
            .is_empty()
    );
}

#[test]
fn state_keys_quote_minus_one_fails_before_selected_key_materialization() {
    let key_text = "pick/0000";
    let mut host = CoreHost::new();
    host.insert_state_value(key_text, b"value");
    let mut vm = IVM::new(u64::MAX);
    let prefix: StatePath = "pick".parse().expect("prefix");
    let prefix_payload = norito::to_bytes(&prefix).expect("encode prefix");
    let prefix_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &prefix_payload))
        .expect("allocate prefix");
    vm.load_program(&assemble_state_map_read_program(
        &[
            encoding::wide::encode_syscallx(syscalls::SYSCALL_STATE_KEYS),
            encoding::wide::encode_halt(),
        ],
        prefix.as_ref(),
    ))
    .expect("load program");
    vm.set_register(10, prefix_ptr);
    vm.set_register(11, 0);
    vm.set_register(12, 1);
    let (_, response_tail) =
        crate::host::state_keys_response_tail_after_item(0, 0, key_text).expect("response tail");
    let scan_work =
        u64::try_from(prefix_payload.len() + 1 + key_text.len()).expect("scan work fits");
    let combined = STATE_QUERY_GAS_BASE
        .saturating_add(scan_work)
        .saturating_add(u64::try_from(response_tail).expect("response fits"));
    vm.set_gas_limit(combined.saturating_add(4));

    assert_eq!(vm.run_with_host(&mut host), Err(VMError::OutOfGas));
    assert_eq!(host.state_scan_examined.load(Ordering::Relaxed), 1);
    assert!(host.access_log.read_keys.is_empty());
    assert_eq!(vm.register(10), prefix_ptr);
    assert_eq!(vm.register(11), 0);
    assert_eq!(vm.register(12), 1);
}

#[test]
fn hostile_state_scan_stops_before_the_unaffordable_nth_key() {
    const FAILING_ITEM: u64 = 8;
    let mut host = CoreHost::new();
    for index in 0..64 {
        host.insert_state_value(format!("scan/{index:04}"), b"value");
    }
    let mut vm = IVM::new(u64::MAX);
    let prefix: StatePath = "scan".parse().expect("prefix");
    let prefix_payload = norito::to_bytes(&prefix).expect("encode prefix");
    let prefix_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &prefix_payload))
        .expect("allocate prefix");
    vm.load_program(&assemble_state_map_read_program(
        &[
            encoding::wide::encode_syscallx(syscalls::SYSCALL_STATE_KEYS),
            encoding::wide::encode_halt(),
        ],
        prefix.as_ref(),
    ))
    .expect("load program");
    vm.set_register(10, prefix_ptr);
    vm.set_register(11, u64::MAX);
    vm.set_register(12, syscalls::STATE_KEYS_MAX_ITEMS);
    let empty_tail = crate::host::state_keys_prepare_minimum(
        prefix_payload.len(),
        syscalls::STATE_KEYS_MAX_ITEMS,
    )
    .expect("empty page minimum")
    .saturating_sub(crate::host::state_path_gas(prefix_payload.len()));
    let key_len = "scan/0000".len();
    let failing_work = u64::try_from(prefix_payload.len())
        .expect("prefix fits")
        .saturating_add(
            FAILING_ITEM.saturating_mul(1 + u64::try_from(key_len).expect("key length fits")),
        );
    let reserve = STATE_QUERY_GAS_BASE
        .saturating_add(failing_work)
        .saturating_add(empty_tail)
        .saturating_sub(1);
    vm.set_gas_limit(reserve.saturating_add(5));

    assert_eq!(vm.run_with_host(&mut host), Err(VMError::OutOfGas));
    assert_eq!(
        host.state_scan_examined.load(Ordering::Relaxed),
        FAILING_ITEM - 1
    );
    assert!(host.access_log.read_keys.is_empty());
    assert_eq!(vm.register(10), prefix_ptr);
    assert_eq!(vm.register(11), u64::MAX);
    assert_eq!(vm.register(12), syscalls::STATE_KEYS_MAX_ITEMS);
}

#[test]
fn state_get_quote_minus_one_observes_no_state_or_guest_output() {
    let mut host = CoreHost::new();
    host.insert_state_value("large", vec![0xabu8; syscalls::STATE_MAX_VALUE_BYTES]);
    let mut vm = IVM::new(u64::MAX);
    let key: StatePath = "large".parse().expect("state key");
    let key_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(
            PointerType::NoritoBytes,
            &norito::to_bytes(&key).expect("encode key"),
        ))
        .expect("alloc key");
    let program = assemble_state_value_read_program(
        &[
            encoding::wide::encode_sys(
                instruction::wide::system::SCALL,
                syscalls::SYSCALL_STATE_GET as u8,
            ),
            encoding::wide::encode_halt(),
        ],
        key.as_ref(),
    );
    vm.load_program(&program).expect("load program");
    vm.set_register(10, key_ptr);
    vm.set_register(11, 0xfeed);
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_STATE_GET, &vm)
        .expect("quote bounded maximum value");
    vm.set_gas_limit(quote.saturating_add(4));

    let error = vm
        .run_with_host(&mut host)
        .expect_err("response cost exceeds the available syscall reserve");

    assert_eq!(error, VMError::OutOfGas);
    assert_eq!(
        vm.remaining_gas(),
        quote - 1,
        "an unaffordable up-front quote performs no host work and is not debited"
    );
    assert!(
        !host.access_log.read_keys.contains("large"),
        "preparation must reject quote-minus-one before the host observes the state key"
    );
    assert_eq!(
        vm.register(10),
        key_ptr,
        "STATE_GET must not allocate output"
    );
    assert_eq!(vm.register(11), 0xfeed, "STATE_GET must not mutate outputs");
}

#[test]
fn state_len_of_maximum_value_uses_only_the_path_quote() {
    let mut host = CoreHost::new();
    host.insert_state_value("maximum", vec![0x5au8; syscalls::STATE_MAX_VALUE_BYTES]);
    let mut vm = IVM::new(u64::MAX);
    let key: StatePath = "maximum".parse().expect("state key");
    let key_payload = norito::to_bytes(&key).expect("encode key");
    let key_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &key_payload))
        .expect("allocate key");
    vm.load_program(&assemble_state_value_read_program(
        &[
            encoding::wide::encode_syscallx(syscalls::SYSCALL_STATE_LEN),
            encoding::wide::encode_halt(),
        ],
        key.as_ref(),
    ))
    .expect("load program");
    vm.set_register(10, key_ptr);
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_STATE_LEN, &vm)
        .expect("quote state length");
    assert_eq!(quote, crate::host::state_path_gas(key_payload.len()));
    vm.set_gas_limit(quote.saturating_add(5));

    vm.run_with_host(&mut host)
        .expect("read maximum value length");
    assert_eq!(vm.register(10), syscalls::STATE_MAX_VALUE_BYTES as u64);
    assert_eq!(vm.register(11), 1);
    assert!(host.access_log.read_keys.contains("maximum"));
}

#[test]
fn unaffordable_state_set_does_not_decode_or_mutate_before_quote_debit() {
    let mut vm = IVM::new(u64::MAX);
    let program = assemble_state_value_write_program(
        &[
            encoding::wide::encode_sys(
                instruction::wide::system::SCALL,
                syscalls::SYSCALL_STATE_SET as u8,
            ),
            encoding::wide::encode_halt(),
        ],
        "declared",
    );
    vm.load_program(&program).expect("load program");
    let path_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(
            PointerType::NoritoBytes,
            b"hash-valid but not a canonical Norito StatePath",
        ))
        .expect("allocate malformed state path");
    let value_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &[0xabu8; 128]))
        .expect("allocate state value");
    vm.set_register(10, path_ptr);
    vm.set_register(11, value_ptr);
    let mut host = CoreHost::new();
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_STATE_SET, &vm)
        .expect("preparation must inspect headers only");
    vm.set_gas_limit(quote.saturating_add(4));

    let error = vm
        .run_with_host(&mut host)
        .expect_err("the state quote is one gas beyond the post-SCALL budget");

    assert_eq!(error, VMError::OutOfGas);
    assert!(host.state.keys().next().is_none());
    assert!(host.access_log.read_keys.is_empty());
    assert!(host.access_log.write_keys.is_empty());
    assert_eq!(vm.register(10), path_ptr);
    assert_eq!(vm.register(11), value_ptr);
}

#[test]
fn decode_int_syscall_sets_register() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(CoreHost::new());
    let payload = norito::to_bytes(&12345i64).expect("encode i64");
    let tlv = make_tlv(&payload);
    let ptr = vm.alloc_input_tlv(&tlv).expect("alloc tlv");
    let program = assemble_program(&[
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            syscalls::SYSCALL_DECODE_INT as u8,
        ),
        encoding::wide::encode_halt(),
    ]);
    vm.load_program(&program).expect("load program");
    vm.set_register(10, ptr);
    vm.run().expect("run");
    assert_eq!(vm.register(10), 12345);
}

#[test]
fn core_host_schema_helpers_charge_payload_bytes() {
    let mut vm = IVM::new(u64::MAX);
    let mut host = CoreHost::new();
    let schema: Name = "Order".parse().expect("schema name");
    let json = Json::from_str_norito(r#"{"qty":10,"side":"buy"}"#).expect("json");
    let schema_bytes = norito::to_bytes(&schema).expect("encode schema");
    let json_bytes = norito::to_bytes(&json).expect("encode json");
    let schema_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &schema_bytes))
        .expect("alloc schema");
    let json_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Json, &json_bytes))
        .expect("alloc json");

    vm.set_register(10, schema_ptr);
    vm.set_register(11, json_ptr);
    let encode_gas = host
        .syscall(syscalls::SYSCALL_SCHEMA_ENCODE, &mut vm)
        .expect("schema encode");
    let encoded_ptr = vm.register(10);
    let encoded = vm.validate_tlv(encoded_ptr).expect("encoded tlv");
    assert_eq!(encoded.type_id, PointerType::NoritoBytes);
    let encoded_len = encoded.payload.len();
    assert_eq!(
        encode_gas,
        CoreHost::schema_gas(json_bytes.len(), encoded_len)
    );

    vm.set_register(10, schema_ptr);
    vm.set_register(11, encoded_ptr);
    let decode_gas = host
        .syscall(syscalls::SYSCALL_SCHEMA_DECODE, &mut vm)
        .expect("schema decode");
    let decoded = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("decoded tlv");
    assert_eq!(decoded.type_id, PointerType::Json);
    assert_eq!(
        decode_gas,
        CoreHost::schema_gas(encoded_len, decoded.payload.len())
    );

    vm.set_register(10, schema_ptr);
    let info_gas = host
        .syscall(syscalls::SYSCALL_SCHEMA_INFO, &mut vm)
        .expect("schema info");
    let info = vm.validate_tlv(vm.register(10)).expect("info tlv");
    assert_eq!(info.type_id, PointerType::Json);
    assert_eq!(
        info_gas,
        CoreHost::schema_gas(schema_bytes.len(), info.payload.len())
    );
}

#[test]
fn schema_prepare_reserves_without_side_effects() {
    let host = CoreHost::new();
    let mut vm = IVM::new(u64::MAX);
    let schema: Name = "Order".parse().expect("schema name");
    let json = Json::from_str_norito(&format!(
        r#"{{"qty":9223372036854775807,"side":"{}"}}"#,
        "cd".repeat(8 * 1024)
    ))
    .expect("large JSON");
    let schema_payload = norito::to_bytes(&schema).expect("encode schema");
    let json_payload = norito::to_bytes(&json).expect("encode JSON");
    let schema_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &schema_payload))
        .expect("allocate schema TLV");
    let json_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Json, &json_payload))
        .expect("allocate JSON TLV");
    vm.set_register(10, schema_ptr);
    vm.set_register(11, json_ptr);
    let r10_before = vm.register(10);
    let r11_before = vm.register(11);
    let paths_before = host.state_paths();
    let writes_before = vm.memory.write_log();
    crate::memory::reset_memory_clone_count();

    let quote = host
        .prepare_syscall(syscalls::SYSCALL_SCHEMA_ENCODE, &vm)
        .expect("quote schema encode");
    assert_eq!(crate::memory::memory_clone_count(), 0);
    assert_eq!(vm.memory.write_log(), writes_before);
    assert_eq!(vm.register(10), r10_before, "quote must not mutate r10");
    assert_eq!(vm.register(11), r11_before, "quote must not mutate r11");
    assert_eq!(
        host.state_paths(),
        paths_before,
        "quote must not mutate state"
    );

    let mut execution_host = host.clone();
    let mut execution_vm = vm.clone();
    let actual = execution_host
        .syscall(syscalls::SYSCALL_SCHEMA_ENCODE, &mut execution_vm)
        .expect("execute schema encode");
    assert!(actual <= quote);
    assert!(quote < vm.remaining_gas());
    assert!(quote > u64::try_from(json_payload.len()).expect("length fits"));
}

#[test]
fn schema_prepare_validates_headers_without_decoding_payloads() {
    let host = CoreHost::new();
    let schema: Name = "Order".parse().expect("schema name");
    let schema_payload = norito::to_bytes(&schema).expect("encode schema");

    let mut wrong_type_vm = IVM::new(10_000);
    let schema_ptr = wrong_type_vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &schema_payload))
        .expect("allocate schema TLV");
    let value_ptr = wrong_type_vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Blob, b"{}"))
        .expect("allocate wrong value TLV");
    wrong_type_vm.set_register(10, schema_ptr);
    wrong_type_vm.set_register(11, value_ptr);
    assert!(matches!(
        host.prepare_syscall(syscalls::SYSCALL_SCHEMA_ENCODE, &wrong_type_vm),
        Err(VMError::NoritoInvalid)
    ));

    let mut malformed_vm = IVM::new(10_000);
    let schema_ptr = malformed_vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &schema_payload))
        .expect("allocate schema TLV");
    let value_ptr = malformed_vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Json, &[0xff, 0x00, 0x80]))
        .expect("allocate malformed JSON TLV");
    malformed_vm.set_register(10, schema_ptr);
    malformed_vm.set_register(11, value_ptr);
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_SCHEMA_ENCODE, &malformed_vm)
        .expect("header-valid malformed payload receives a safe bound");
    assert!(quote > 3);
    assert!(quote > malformed_vm.remaining_gas());
    assert_eq!(malformed_vm.register(10), schema_ptr);
    assert_eq!(malformed_vm.register(11), value_ptr);
}

#[test]
fn codec_prepare_rejects_unknown_and_unsupported_pointer_types_from_the_header() {
    let host = CoreHost::new();
    let mut unknown = make_pointer_tlv(PointerType::Json, b"{}");
    unknown[..2].copy_from_slice(&u16::MAX.to_be_bytes());
    let unsupported = make_pointer_tlv(PointerType::AccountId, b"not decoded during quote");

    for (label, envelope) in [("unknown", unknown), ("unsupported", unsupported)] {
        let mut vm = IVM::new(10_000);
        let pointer = vm
            .alloc_input_tlv(&envelope)
            .expect("allocate wrong-type envelope");
        vm.set_register(10, pointer);
        assert_eq!(
            host.prepare_syscall(syscalls::SYSCALL_JSON_DECODE, &vm),
            Err(VMError::NoritoInvalid),
            "{label} pointer types must fail closed before gas debit"
        );
    }
}

#[test]
fn json_get_json_quote_reserves_heap_sized_pointer_output() {
    let host = CoreHost::new();
    let mut vm = IVM::new(u64::MAX);
    let syscall = crate::encoding::wide::encode_sys(
        crate::instruction::wide::system::SCALL,
        u8::try_from(syscalls::SYSCALL_JSON_GET_JSON).expect("syscall fits u8"),
    );
    let mut program = syscall.to_le_bytes().to_vec();
    program.extend_from_slice(&crate::encoding::wide::encode_halt().to_le_bytes());
    vm.load_code(&program).expect("load JSON getter program");
    let large_field = "x".repeat((Memory::INPUT_SIZE as usize) * 2);
    let json = Json::from(norito::json!({ "field": large_field }));
    let json_payload = norito::to_bytes(&json).expect("encode JSON");
    let key: Name = "field".parse().expect("key");
    let key_payload = norito::to_bytes(&key).expect("encode key");
    let json_pointer = vm
        .alloc_host_tlv(&make_pointer_tlv(PointerType::Json, &json_payload))
        .expect("allocate JSON TLV");
    let key_pointer = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &key_payload))
        .expect("allocate key TLV");
    vm.set_register(10, json_pointer);
    vm.set_register(11, key_pointer);

    let quote = host
        .prepare_syscall(syscalls::SYSCALL_JSON_GET_JSON, &vm)
        .expect("quote JSON getter");
    let expected = CoreHost::json_gas(
        json_payload.len().saturating_add(key_payload.len()),
        CoreHost::maximum_host_pointer_output_payload().saturating_add(16),
    );

    assert_eq!(quote, expected);
    assert_eq!(
        CoreHost::maximum_host_pointer_output_payload(),
        usize::try_from(Memory::HEAP_SIZE.max(Memory::INPUT_SIZE))
            .expect("V1 memory size fits usize")
            - (7 + iroha_crypto::Hash::LENGTH)
    );
    assert!(
        quote
            > CoreHost::json_gas(
                json_payload.len().saturating_add(key_payload.len()),
                Memory::INPUT_SIZE as usize + 16,
            ),
        "JSON_GET_JSON must reserve beyond the fixed INPUT arena"
    );

    let mut direct_vm = vm.clone();
    let actual = CoreHost::new()
        .syscall(syscalls::SYSCALL_JSON_GET_JSON, &mut direct_vm)
        .expect("execute heap-sized JSON getter");
    assert!(actual <= quote, "actual gas must fit the prepared quote");

    let mut host = host;
    vm.run_with_host(&mut host)
        .expect("dispatcher must not trap on the heap-sized JSON result");
    let (some, words) = crate::sum::read_words(
        &vm,
        vm.register(10),
        crate::sum::SumLayoutV1::option(1).expect("JSON option layout"),
    )
    .expect("read JSON option");
    assert!(some);
    let output_pointer = words[0];
    assert!((Memory::HEAP_START..Memory::INPUT_START).contains(&output_pointer));
    let output = vm
        .validate_tlv(output_pointer)
        .expect("heap-backed JSON result");
    assert_eq!(output.type_id, PointerType::Json);
    assert!(output.payload.len() > Memory::INPUT_SIZE as usize);
}

#[test]
fn codec_results_spill_to_owned_heap_after_input_exhaustion() {
    let mut vm = IVM::new(u64::MAX);
    vm.alloc_input_tlv(&vec![0; Memory::INPUT_SIZE as usize])
        .expect("fill INPUT exactly");

    CoreHost::new()
        .syscall(syscalls::SYSCALL_JSON_OBJECT, &mut vm)
        .expect("materialize codec result after INPUT exhaustion");

    let output_pointer = vm.register(10);
    assert!((Memory::HEAP_START..Memory::INPUT_START).contains(&output_pointer));
    let output = vm
        .validate_tlv(output_pointer)
        .expect("validate HEAP result");
    assert_eq!(output.type_id, PointerType::Json);
    let decoded: Json = decode_from_bytes(output.payload).expect("decode empty JSON object");
    assert_eq!(decoded, Json::from(njson::Value::Object(njson::Map::new())));
}

#[test]
fn json_get_json_rejects_forged_regions_and_corrupted_heap_envelopes() {
    let json = Json::from(norito::json!({ "field": { "nested": true } }));
    let json_payload = norito::to_bytes(&json).expect("encode JSON fixture");
    let json_envelope = make_pointer_tlv(PointerType::Json, &json_payload);
    let key: Name = "field".parse().expect("field key");
    let key_payload = norito::to_bytes(&key).expect("encode field key");

    for (label, pointer) in [
        ("unallocated HEAP", Memory::HEAP_START),
        ("OUTPUT", Memory::OUTPUT_START),
        ("stack", Memory::STACK_START),
    ] {
        let mut vm = IVM::new(u64::MAX);
        vm.store_bytes(pointer, &json_envelope)
            .unwrap_or_else(|error| panic!("store {label} JSON envelope: {error:?}"));
        let key_pointer = vm
            .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &key_payload))
            .expect("allocate field key");
        vm.set_register(10, pointer);
        vm.set_register(11, key_pointer);
        let registers_before = [vm.register(10), vm.register(11)];
        let writes_before = vm.memory.write_log();

        assert_eq!(
            CoreHost::new().prepare_syscall(syscalls::SYSCALL_JSON_GET_JSON, &vm),
            Err(VMError::NoritoInvalid),
            "{label} bytes must fail during quote preparation"
        );
        assert_eq!([vm.register(10), vm.register(11)], registers_before);
        assert_eq!(vm.memory.write_log(), writes_before);
        assert_eq!(
            CoreHost::new().syscall(syscalls::SYSCALL_JSON_GET_JSON, &mut vm),
            Err(VMError::NoritoInvalid),
            "{label} bytes must fail during execution"
        );
        assert_eq!([vm.register(10), vm.register(11)], registers_before);
    }

    let mut partial_vm = IVM::new(u64::MAX);
    let owned_json_bytes = json_envelope
        .len()
        .checked_sub(8)
        .expect("JSON envelope exceeds one HEAP alignment unit");
    let partial_pointer = partial_vm
        .alloc_heap(u64::try_from(owned_json_bytes).expect("partial TLV length fits u64"))
        .expect("allocate truncated HEAP range");
    partial_vm
        .store_bytes(partial_pointer, &json_envelope)
        .expect("store across unowned HEAP boundary");
    let key_pointer = partial_vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &key_payload))
        .expect("allocate partial-case key");
    partial_vm.set_register(10, partial_pointer);
    partial_vm.set_register(11, key_pointer);
    assert_eq!(
        CoreHost::new().prepare_syscall(syscalls::SYSCALL_JSON_GET_JSON, &partial_vm),
        Err(VMError::NoritoInvalid)
    );

    let mut corrupted_vm = IVM::new(u64::MAX);
    let mut corrupted = json_envelope;
    let last = corrupted.len() - 1;
    corrupted[last] ^= 1;
    let corrupted_pointer = corrupted_vm
        .alloc_host_tlv(&corrupted)
        .expect("allocate hash-corrupted JSON envelope");
    let key_pointer = corrupted_vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &key_payload))
        .expect("allocate corrupted-case key");
    corrupted_vm.set_register(10, corrupted_pointer);
    corrupted_vm.set_register(11, key_pointer);
    CoreHost::new()
        .prepare_syscall(syscalls::SYSCALL_JSON_GET_JSON, &corrupted_vm)
        .expect("header-only quote remains bounded for a corrupted payload hash");
    let registers_before = [corrupted_vm.register(10), corrupted_vm.register(11)];
    assert_eq!(
        CoreHost::new().syscall(syscalls::SYSCALL_JSON_GET_JSON, &mut corrupted_vm),
        Err(VMError::NoritoInvalid)
    );
    assert_eq!(
        [corrupted_vm.register(10), corrupted_vm.register(11)],
        registers_before
    );
}

fn configure_oversized_codec_case(vm: &mut IVM, number: u32, oversized_pointer: u64) {
    let key: Name = "field".parse().expect("codec fixture key");
    let key_payload = norito::to_bytes(&key).expect("encode codec fixture key");
    let key_pointer = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &key_payload))
        .expect("allocate codec fixture key");
    match number {
        syscalls::SYSCALL_SCHEMA_ENCODE | syscalls::SYSCALL_SCHEMA_DECODE => {
            vm.set_register(10, key_pointer);
            vm.set_register(11, oversized_pointer);
        }
        syscalls::SYSCALL_JSON_SET_I64
        | syscalls::SYSCALL_JSON_GET_JSON
        | syscalls::SYSCALL_JSON_GET_NAME => {
            vm.set_register(10, oversized_pointer);
            vm.set_register(11, key_pointer);
            vm.set_register(12, 1);
        }
        _ => vm.set_register(10, oversized_pointer),
    }
}

fn generic_codec_input_cap_cases() -> [(u32, PointerType); 7] {
    [
        (syscalls::SYSCALL_SCHEMA_ENCODE, PointerType::Json),
        (syscalls::SYSCALL_SCHEMA_DECODE, PointerType::NoritoBytes),
        (syscalls::SYSCALL_JSON_ENCODE, PointerType::Json),
        (syscalls::SYSCALL_JSON_DECODE, PointerType::NoritoBytes),
        (syscalls::SYSCALL_JSON_SET_I64, PointerType::Json),
        (syscalls::SYSCALL_JSON_GET_NAME, PointerType::Json),
        (syscalls::SYSCALL_NAME_DECODE, PointerType::NoritoBytes),
    ]
}

#[test]
fn codec_prepare_rejects_over_generic_cap_owned_payloads_without_output_mutation() {
    let host = CoreHost::new();
    let payload = vec![0x5a; gas::HOST_CODEC_MAX_INPUT_BYTES + 1];
    for (number, pointer_type) in generic_codec_input_cap_cases() {
        let mut vm = IVM::new(u64::MAX);
        let oversized_pointer = vm
            .alloc_input_tlv(&make_pointer_tlv(pointer_type, &payload))
            .expect("allocate oversized codec fixture");
        configure_oversized_codec_case(&mut vm, number, oversized_pointer);
        let registers_before = [vm.register(10), vm.register(11), vm.register(12)];
        let writes_before = vm.memory.write_log();

        assert_eq!(
            host.prepare_syscall(number, &vm),
            Err(VMError::NoritoInvalid),
            "oversized owned payload for syscall {number:#x} must fail before debit"
        );
        assert_eq!(
            [vm.register(10), vm.register(11), vm.register(12)],
            registers_before,
            "preparation for syscall {number:#x} mutated output registers"
        );
        assert_eq!(
            vm.memory.write_log(),
            writes_before,
            "preparation for syscall {number:#x} mutated guest memory"
        );
    }
}

#[test]
fn codec_prepare_rejects_over_cap_code_literals_without_output_mutation() {
    let host = CoreHost::new();
    let payload = vec![0xa5; gas::HOST_CODEC_MAX_INPUT_BYTES + 1];
    for (number, pointer_type) in generic_codec_input_cap_cases() {
        let literal = make_pointer_tlv(pointer_type, &payload);
        let (program, literal_pointers) = assemble_program_with_literals(&[&literal]);
        let mut vm = IVM::new(u64::MAX);
        vm.load_program(&program)
            .expect("load oversized literal fixture");
        configure_oversized_codec_case(&mut vm, number, literal_pointers[0]);
        let registers_before = [vm.register(10), vm.register(11), vm.register(12)];
        let writes_before = vm.memory.write_log();

        assert_eq!(
            host.prepare_syscall(number, &vm),
            Err(VMError::NoritoInvalid),
            "oversized literal payload for syscall {number:#x} must fail before debit"
        );
        assert_eq!(
            [vm.register(10), vm.register(11), vm.register(12)],
            registers_before,
            "literal preparation for syscall {number:#x} mutated output registers"
        );
        assert_eq!(
            vm.memory.write_log(),
            writes_before,
            "literal preparation for syscall {number:#x} mutated guest memory"
        );
    }
}

#[test]
fn near_codec_input_cap_quote_covers_successful_execution() {
    let mut low = 0_usize;
    let mut high = gas::HOST_CODEC_MAX_INPUT_BYTES;
    let mut selected = None;
    while low <= high {
        let middle = low + (high - low) / 2;
        let json = Json::from_str_norito(&format!(r#"{{"payload":"{}"}}"#, "x".repeat(middle)))
            .expect("construct near-cap JSON");
        let payload = norito::to_bytes(&json).expect("encode near-cap JSON");
        if payload.len() <= gas::HOST_CODEC_MAX_INPUT_BYTES {
            selected = Some(payload);
            low = middle.saturating_add(1);
        } else if middle == 0 {
            break;
        } else {
            high = middle - 1;
        }
    }
    let payload = selected.expect("one JSON payload fits the codec cap");
    assert!(
        gas::HOST_CODEC_MAX_INPUT_BYTES.saturating_sub(payload.len()) < 64,
        "fixture should exercise the cap, got {} of {} bytes",
        payload.len(),
        gas::HOST_CODEC_MAX_INPUT_BYTES
    );

    let mut vm = IVM::new(u64::MAX);
    let pointer = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Json, &payload))
        .expect("allocate near-cap JSON");
    vm.set_register(10, pointer);
    let mut host = CoreHost::new();
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_JSON_ENCODE, &vm)
        .expect("quote near-cap JSON encode");
    let actual = host
        .syscall(syscalls::SYSCALL_JSON_ENCODE, &mut vm)
        .expect("execute near-cap JSON encode");
    assert!(actual <= quote, "actual {actual} exceeds quote {quote}");
    let output = vm
        .validate_tlv(vm.register(10))
        .expect("near-cap JSON output");
    assert!(output.payload.len() <= gas::HOST_CODEC_MAX_OUTPUT_BYTES);
}

#[test]
fn schema_encode_preflights_exact_gas_before_guest_output() {
    let mut host = CoreHost::new();
    let mut vm = IVM::new(u64::MAX);
    let schema: Name = "Order".parse().expect("schema name");
    let json = Json::from_str_norito(&format!(
        r#"{{"qty":9223372036854775807,"side":"{}"}}"#,
        "cd".repeat(1024)
    ))
    .expect("large JSON");
    let schema_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(
            PointerType::Name,
            &norito::to_bytes(&schema).expect("encode schema"),
        ))
        .expect("allocate schema TLV");
    let json_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(
            PointerType::Json,
            &norito::to_bytes(&json).expect("encode JSON"),
        ))
        .expect("allocate JSON TLV");
    let scall = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(syscalls::SYSCALL_SCHEMA_ENCODE).expect("syscall id fits in u8"),
    );
    let program = assemble_program(&[scall, encoding::wide::encode_halt()]);
    vm.load_program(&program).expect("load schema program");
    vm.set_register(10, schema_ptr);
    vm.set_register(11, json_ptr);
    vm.set_gas_limit(20);

    let error = vm
        .run_with_host(&mut host)
        .expect_err("schema response exceeds the syscall reserve");

    assert_eq!(error, VMError::OutOfGas);
    assert_eq!(
        vm.remaining_gas(),
        20 - gas::cost_of(scall).expect("SCALL is scheduled"),
        "an unaffordable syscall quote must not be partially debited"
    );
    assert_eq!(
        vm.register(10),
        schema_ptr,
        "must not allocate guest output"
    );
    assert_eq!(vm.register(11), json_ptr, "must not mutate arguments");
}

#[test]
fn core_host_codec_helpers_charge_payload_bytes() {
    let mut vm = IVM::new(u64::MAX);
    let mut host = CoreHost::new();
    load_state_map_schema(&mut vm, "orders", EmbeddedStateType::Int);

    vm.set_register(10, 42);
    let encode_int_gas = host
        .syscall(syscalls::SYSCALL_ENCODE_INT, &mut vm)
        .expect("encode int");
    let int_ptr = vm.register(10);
    let int_tlv = vm.validate_tlv(int_ptr).expect("int tlv");
    let int_len = int_tlv.payload.len();
    assert_eq!(encode_int_gas, CoreHost::numeric_payload_gas(0, int_len));
    vm.set_register(10, int_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_DECODE_INT, &mut vm),
        Ok(CoreHost::numeric_payload_gas(int_len, 0))
    );

    let base: Name = "orders".parse().expect("base name");
    let base_bytes = norito::to_bytes(&base).expect("encode base");
    let base_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &base_bytes))
        .expect("alloc base");
    let key_bytes = crate::numeric_tlv::encode_int(&iroha_primitives::bigint::BigInt::from_i128(7))
        .expect("encode canonical int key");
    let key_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &key_bytes))
        .expect("alloc key");
    vm.set_register(10, base_ptr);
    vm.set_register(11, key_ptr);
    let path_norito_gas = host
        .syscall(syscalls::SYSCALL_BUILD_PATH_KEY_NORITO, &mut vm)
        .expect("path norito key");
    let path_norito_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("path norito tlv");
    assert_eq!(path_norito_tlv.type_id, PointerType::NoritoBytes);
    let path_name: StatePath =
        norito::decode_from_bytes(path_norito_tlv.payload).expect("decode canonical path");
    assert_eq!(
        path_name.as_ref(),
        format!("orders/{}", hex::encode(&key_bytes))
    );
    assert_eq!(
        path_norito_gas,
        CoreHost::path_gas(
            base_bytes.len() + key_bytes.len(),
            path_norito_tlv.payload.len()
        )
    );

    let json = Json::from_str_norito(r#"{"qty":10}"#).expect("json");
    let json_bytes = norito::to_bytes(&json).expect("encode json");
    let json_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Json, &json_bytes))
        .expect("alloc json");
    vm.set_register(10, json_ptr);
    let json_encode_gas = host
        .syscall(syscalls::SYSCALL_JSON_ENCODE, &mut vm)
        .expect("json encode");
    let json_encoded_ptr = vm.register(10);
    let json_encoded = vm
        .memory
        .validate_tlv(json_encoded_ptr)
        .expect("json encoded tlv");
    let json_encoded_len = json_encoded.payload.len();
    assert_eq!(
        json_encode_gas,
        CoreHost::json_gas(json_bytes.len(), json_encoded_len)
    );

    vm.set_register(10, json_encoded_ptr);
    let json_decode_gas = host
        .syscall(syscalls::SYSCALL_JSON_DECODE, &mut vm)
        .expect("json decode");
    let decoded_json_ptr = vm.register(10);
    let decoded_json = vm
        .memory
        .validate_tlv(decoded_json_ptr)
        .expect("decoded json tlv");
    assert_eq!(
        json_decode_gas,
        CoreHost::json_gas(json_encoded_len, decoded_json.payload.len())
    );

    let key: Name = "answer".parse().expect("json key");
    let key_name_bytes = norito::to_bytes(&key).expect("encode key name");
    let key_name_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &key_name_bytes))
        .expect("alloc key name");
    vm.set_register(10, 0);
    let object_gas = host
        .syscall(syscalls::SYSCALL_JSON_OBJECT, &mut vm)
        .expect("json object");
    let object_ptr = vm.register(10);
    let object = vm.validate_tlv(object_ptr).expect("object tlv");
    let object_len = object.payload.len();
    assert_eq!(object_gas, CoreHost::json_gas(0, object_len));

    vm.set_register(10, object_ptr);
    vm.set_register(11, key_name_ptr);
    vm.set_register(12, 99);
    let set_gas = host
        .syscall(syscalls::SYSCALL_JSON_SET_I64, &mut vm)
        .expect("json set");
    let object_with_value_ptr = vm.register(10);
    let object_with_value = vm
        .memory
        .validate_tlv(object_with_value_ptr)
        .expect("json set tlv");
    let object_with_value_len = object_with_value.payload.len();
    assert_eq!(
        set_gas,
        CoreHost::json_gas(
            object_len + key_name_bytes.len() + core::mem::size_of::<i64>(),
            object_with_value_len
        )
    );

    vm.set_register(10, object_with_value_ptr);
    vm.set_register(11, key_name_ptr);
    let get_gas = host
        .syscall(syscalls::SYSCALL_JSON_GET_INT, &mut vm)
        .expect("json get");
    let (present, words) = crate::sum::read_words(
        &vm,
        vm.register(10),
        crate::sum::SumLayoutV1::option(1).expect("int Option layout"),
    )
    .expect("read int Option");
    assert!(present, "numeric JSON integer tokens must be accepted");
    assert_eq!(words.len(), 1);
    let int = vm.validate_tlv(words[0]).expect("int TLV");
    assert_eq!(int.type_id, PointerType::Int);
    assert_eq!(
        get_gas,
        CoreHost::json_gas(
            object_with_value_len + key_name_bytes.len(),
            int.payload.len() + 16,
        )
    );

    let name: Name = "wonderland".parse().expect("name");
    let name_bytes = norito::to_bytes(&name).expect("encode name");
    let name_norito_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &name_bytes))
        .expect("alloc name bytes");
    vm.set_register(10, name_norito_ptr);
    let name_decode_gas = host
        .syscall(syscalls::SYSCALL_NAME_DECODE, &mut vm)
        .expect("name decode");
    let name_tlv = vm.validate_tlv(vm.register(10)).expect("name tlv");
    assert_eq!(
        name_decode_gas,
        CoreHost::name_decode_gas(name_bytes.len(), name_tlv.payload.len())
    );
}

#[test]
fn name_decode_rejects_retired_and_noncanonical_payload_forms() {
    let name: Name = "canonical".parse().expect("name");
    let canonical = norito::to_bytes(&name).expect("encode canonical Name");
    let alternate_layout = {
        let _flags = norito::core::DecodeFlagsGuard::enter(0);
        norito::to_bytes(&name).expect("encode alternate Name layout")
    };
    assert_ne!(alternate_layout, canonical);

    for (label, payload) in [
        ("raw UTF-8", name.as_ref().as_bytes().to_vec()),
        (
            "framed String",
            norito::to_bytes(&name.to_string()).expect("encode String"),
        ),
        ("alternate Name layout", alternate_layout),
    ] {
        let mut vm = IVM::new(u64::MAX);
        let pointer = vm
            .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &payload))
            .unwrap_or_else(|error| panic!("allocate {label} payload: {error:?}"));
        vm.set_register(10, pointer);

        assert_eq!(
            CoreHost::new().syscall(syscalls::SYSCALL_NAME_DECODE, &mut vm),
            Err(VMError::DecodeError),
            "{label} must not be accepted as a first-release Name frame"
        );
        assert_eq!(vm.register(10), pointer);
    }
}

fn maximum_state_map_fixture(fill: u8) -> (Name, Vec<u8>) {
    let base: Name = "m"
        .repeat(syscalls::STATE_MAP_MAX_BASE_BYTES)
        .parse()
        .expect("maximum map base");
    let key_payload_len = syscalls::STATE_MAP_MAX_KEY_BYTES;
    let key_payload = make_pointer_tlv(
        PointerType::Blob,
        &vec![fill; key_payload_len - TLV_ENVELOPE_OVERHEAD],
    );
    assert_eq!(key_payload.len(), key_payload_len);
    let path = crate::host::canonical_state_map_path(&base, &key_payload)
        .expect("maximum bounded map path");
    assert_eq!(
        path.as_ref().len(),
        syscalls::STATE_MAP_MAX_BASE_BYTES + 1 + 2 * syscalls::STATE_MAP_MAX_KEY_BYTES
    );
    assert_eq!(
        crate::host::state_path_payload_len(&path).expect("framed path length"),
        norito::to_bytes(&path).expect("encode maximum path").len()
    );
    (base, key_payload)
}

#[test]
fn maximum_state_map_path_roundtrips_into_durable_state() {
    let (base, key_payload) = maximum_state_map_fixture(0x5a);
    let base_payload = norito::to_bytes(&base).expect("encode maximum base");
    let mut vm = IVM::new(u64::MAX);
    load_state_map_schema(&mut vm, base.as_ref(), EmbeddedStateType::Bytes);
    let base_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &base_payload))
        .expect("allocate base");
    let key_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &key_payload))
        .expect("allocate key");
    vm.set_register(10, base_ptr);
    vm.set_register(11, key_ptr);
    let mut host = CoreHost::new();
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_BUILD_PATH_KEY_NORITO, &vm)
        .expect("quote maximum path");
    let actual = host
        .syscall(syscalls::SYSCALL_BUILD_PATH_KEY_NORITO, &mut vm)
        .expect("build maximum path");
    assert!(actual <= quote);
    let path_ptr = vm.register(10);
    let path_tlv = vm.validate_tlv(path_ptr).expect("path TLV");
    assert_eq!(path_tlv.type_id, PointerType::NoritoBytes);
    let path: StatePath = norito::decode_from_bytes(path_tlv.payload).expect("decode path");
    assert!(
        crate::host::state_path_payload_len(&path).expect("path length")
            <= syscalls::STATE_MAX_PATH_FRAME_BYTES
    );

    let value = bytes_state_value_record(b"roundtrip");
    let value_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &value))
        .expect("allocate value");
    vm.set_register(10, path_ptr);
    vm.set_register(11, value_ptr);
    host.syscall(syscalls::SYSCALL_STATE_SET, &mut vm)
        .expect("store under maximum path");
    assert_eq!(
        host.state_bytes(path.as_ref()).as_deref(),
        Some(value.as_slice())
    );
}

#[test]
fn state_map_path_quote_minus_one_allocates_no_output() {
    let (base, key_payload) = maximum_state_map_fixture(0x3c);
    let base_payload = norito::to_bytes(&base).expect("encode maximum base");
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&assemble_state_map_program(
        &[
            encoding::wide::encode_sys(
                instruction::wide::system::SCALL,
                syscalls::SYSCALL_BUILD_PATH_KEY_NORITO as u8,
            ),
            encoding::wide::encode_halt(),
        ],
        base.as_ref(),
        EmbeddedStateType::Bytes,
    ))
    .expect("load program");
    let base_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &base_payload))
        .expect("allocate base");
    let key_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &key_payload))
        .expect("allocate key");
    vm.set_register(10, base_ptr);
    vm.set_register(11, key_ptr);
    let mut host = CoreHost::new();
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_BUILD_PATH_KEY_NORITO, &vm)
        .expect("quote path");
    vm.set_gas_limit(quote.saturating_add(4));

    assert_eq!(vm.run_with_host(&mut host), Err(VMError::OutOfGas));
    assert_eq!(vm.register(10), base_ptr);
    assert_eq!(vm.register(11), key_ptr);
    assert!(host.state_paths().is_empty());
}

#[test]
fn state_map_path_rejects_oversized_key_during_preparation() {
    let base: Name = "map".parse().expect("base");
    let base_payload = norito::to_bytes(&base).expect("encode base");
    let key_payload = vec![0u8; syscalls::STATE_MAP_MAX_KEY_BYTES + 1];
    let mut vm = IVM::new(u64::MAX);
    let base_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, &base_payload))
        .expect("allocate base");
    let key_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::NoritoBytes, &key_payload))
        .expect("allocate key");
    vm.set_register(10, base_ptr);
    vm.set_register(11, key_ptr);
    let host = CoreHost::new();
    assert_eq!(
        host.prepare_syscall(syscalls::SYSCALL_BUILD_PATH_KEY_NORITO, &vm),
        Err(VMError::NoritoInvalid)
    );
}

#[test]
fn decode_int_syscall_rejects_non_norito_i64_payloads() {
    let program = assemble_program(&[
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            syscalls::SYSCALL_DECODE_INT as u8,
        ),
        encoding::wide::encode_halt(),
    ]);
    let cases = vec![
        ("utf8-decimal", b"-77".to_vec()),
        (
            "norito-string",
            norito::to_bytes(&"-19".to_string()).expect("encode string"),
        ),
    ];

    for (label, payload) in cases {
        let mut vm = IVM::new(u64::MAX);
        vm.set_host(CoreHost::new());
        let ptr = vm
            .alloc_input_tlv(&make_tlv(&payload))
            .expect("alloc payload tlv");
        vm.load_program(&program).expect("load program");
        vm.set_register(10, ptr);
        let err = vm
            .run()
            .expect_err("decode_int should reject non-i64 payload");
        assert!(
            matches!(err, VMError::DecodeError),
            "decode_int payload variant {label} should yield DecodeError, got {err:?}"
        );
    }
}

#[test]
fn tlv_eq_syscall_compares_payloads() {
    let mut direct_vm = IVM::new(u64::MAX);
    let mut direct_host = CoreHost::new();
    let direct_ptr1 = direct_vm
        .alloc_input_tlv(&make_tlv(b"same"))
        .expect("alloc tlv1");
    let direct_ptr2 = direct_vm
        .alloc_input_tlv(&make_tlv(b"same"))
        .expect("alloc tlv2");
    direct_vm.set_register(10, direct_ptr1);
    direct_vm.set_register(11, direct_ptr2);
    assert_eq!(
        direct_host.syscall(syscalls::SYSCALL_TLV_EQ, &mut direct_vm),
        Ok(CoreHost::tlv_eq_gas(4, 4))
    );
    assert_eq!(direct_vm.register(10), 1);

    let program = assemble_program(&[
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            syscalls::SYSCALL_TLV_EQ as u8,
        ),
        encoding::wide::encode_halt(),
    ]);

    let mut vm = IVM::new(u64::MAX);
    vm.set_host(CoreHost::new());
    let ptr1 = vm.alloc_input_tlv(&make_tlv(b"same")).expect("alloc tlv1");
    let ptr2 = vm.alloc_input_tlv(&make_tlv(b"same")).expect("alloc tlv2");
    vm.load_program(&program).expect("load program");
    vm.set_register(10, ptr1);
    vm.set_register(11, ptr2);
    vm.run().expect("run");
    assert_eq!(vm.register(10), 1);

    let mut vm = IVM::new(u64::MAX);
    vm.set_host(CoreHost::new());
    let ptr1 = vm.alloc_input_tlv(&make_tlv(b"left")).expect("alloc tlv1");
    let ptr2 = vm.alloc_input_tlv(&make_tlv(b"right")).expect("alloc tlv2");
    vm.load_program(&program).expect("load program");
    vm.set_register(10, ptr1);
    vm.set_register(11, ptr2);
    vm.run().expect("run");
    assert_eq!(vm.register(10), 0);
}

#[test]
fn core_host_tlv_eq_rejects_equal_invalid_raw_addresses() {
    let mut vm = IVM::new(u64::MAX);
    let mut host = CoreHost::new();
    vm.set_register(10, Memory::OUTPUT_START);
    vm.set_register(11, Memory::OUTPUT_START);

    assert!(host.prepare_syscall(syscalls::SYSCALL_TLV_EQ, &vm).is_err());
    assert!(host.syscall(syscalls::SYSCALL_TLV_EQ, &mut vm).is_err());

    vm.set_register(10, 0);
    vm.set_register(11, Memory::OUTPUT_START);
    assert!(host.prepare_syscall(syscalls::SYSCALL_TLV_EQ, &vm).is_err());
    assert!(host.syscall(syscalls::SYSCALL_TLV_EQ, &mut vm).is_err());
}

#[test]
fn core_host_debug_log_quote_and_execution_charge_payload_bytes() {
    let mut vm = IVM::new(u64::MAX);
    let pointer = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Blob, &[b'x'; 256]))
        .expect("allocate debug log fixture");
    vm.set_register(10, pointer);
    let mut host = CoreHost::new();

    let quoted = host
        .prepare_syscall(syscalls::SYSCALL_DEBUG_LOG, &vm)
        .expect("quote debug log");
    let actual = host
        .syscall(syscalls::SYSCALL_DEBUG_LOG, &mut vm)
        .expect("execute debug log");
    assert_eq!(quoted, actual);
    assert_eq!(actual, debug_log_gas(256));
}

#[test]
fn core_host_debug_log_accepts_owned_heap_and_rejects_unowned_regions() {
    let mut vm = IVM::new(u64::MAX);
    let envelope = make_pointer_tlv(PointerType::Blob, b"heap-backed debug message");
    let heap_pointer = vm
        .alloc_heap(u64::try_from(envelope.len()).expect("envelope length fits u64"))
        .expect("allocate owned heap envelope");
    vm.store_bytes(heap_pointer, &envelope)
        .expect("store owned heap envelope");
    vm.set_register(10, heap_pointer);
    let mut host = CoreHost::new();

    let quoted = host
        .prepare_syscall(syscalls::SYSCALL_DEBUG_LOG, &vm)
        .expect("quote owned heap debug message");
    let actual = host
        .syscall(syscalls::SYSCALL_DEBUG_LOG, &mut vm)
        .expect("log owned heap debug message");
    assert_eq!(quoted, actual);
    assert_eq!(actual, debug_log_gas(b"heap-backed debug message".len()));

    for forged in [
        Memory::OUTPUT_START,
        Memory::STACK_START,
        Memory::HEAP_START
            .checked_add(vm.memory.heap_allocated_len())
            .expect("unallocated heap pointer fits"),
    ] {
        vm.set_register(10, forged);
        assert_eq!(
            host.prepare_syscall(syscalls::SYSCALL_DEBUG_LOG, &vm),
            Err(VMError::NoritoInvalid),
            "quote accepted forged pointer 0x{forged:016x}"
        );
        assert_eq!(
            host.syscall(syscalls::SYSCALL_DEBUG_LOG, &mut vm),
            Err(VMError::NoritoInvalid),
            "dispatch accepted forged pointer 0x{forged:016x}"
        );
        assert_eq!(vm.register(10), forged);
    }
}

#[test]
fn tlv_len_syscall_charges_payload_bytes() {
    let mut vm = IVM::new(u64::MAX);
    let mut host = CoreHost::new();
    let ptr = vm.alloc_input_tlv(&make_tlv(b"length")).expect("alloc tlv");

    vm.set_register(10, ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_TLV_LEN, &mut vm),
        Ok(CoreHost::tlv_len_gas(6))
    );
    assert_eq!(vm.register(10), 6);
}

#[test]
fn core_host_sysvars_charge_gas() {
    let mut vm = IVM::new(u64::MAX);
    let mut host = CoreHost::new().with_current_time_ms(42);

    assert_eq!(
        host.syscall(syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS, &mut vm),
        Ok(CoreHost::sysvar_gas(0))
    );
    assert_eq!(vm.register(10), 42);

    assert_eq!(
        host.syscall(syscalls::SYSCALL_SYSVAR_CHAIN_ID, &mut vm),
        Ok(CoreHost::sysvar_gas(0))
    );
    assert_eq!(vm.register(10), 0);
}

#[test]
fn pointer_to_norito_roundtrips_via_pointer_from_norito() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(CoreHost::new());
    let ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, b"wonderland"))
        .expect("alloc tlv");
    let program = assemble_program(&[
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            syscalls::SYSCALL_POINTER_TO_NORITO as u8,
        ),
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            syscalls::SYSCALL_POINTER_FROM_NORITO as u8,
        ),
        encoding::wide::encode_halt(),
    ]);
    vm.load_program(&program).expect("load program");
    vm.set_register(10, ptr);
    vm.set_register(11, PointerType::Name as u64);
    vm.run().expect("run");
    let out_ptr = vm.register(10);
    let tlv = vm.validate_tlv(out_ptr).expect("out tlv");
    assert_eq!(tlv.type_id, PointerType::Name);
    assert_eq!(tlv.payload, b"wonderland");
}

#[test]
fn pointer_norito_helpers_charge_envelope_bytes() {
    let mut vm = IVM::new(u64::MAX);
    let mut host = CoreHost::new();
    let payload = b"wonderland";
    let ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, payload))
        .expect("alloc tlv");
    let envelope_len = 2 + 1 + 4 + payload.len() + iroha_crypto::Hash::LENGTH;

    vm.set_register(10, ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_POINTER_TO_NORITO, &mut vm),
        Ok(CoreHost::pointer_gas(envelope_len))
    );
    let wrapped_ptr = vm.register(10);
    let wrapped = vm.validate_tlv(wrapped_ptr).expect("wrapped tlv");
    assert_eq!(wrapped.type_id, PointerType::NoritoBytes);
    assert_eq!(wrapped.payload.len(), envelope_len);

    vm.set_register(10, wrapped_ptr);
    vm.set_register(11, PointerType::Name as u64);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_POINTER_FROM_NORITO, &mut vm),
        Ok(CoreHost::pointer_gas(envelope_len))
    );
    let roundtrip = vm.validate_tlv(vm.register(10)).expect("roundtrip tlv");
    assert_eq!(roundtrip.type_id, PointerType::Name);
    assert_eq!(roundtrip.payload, payload);

    let retired_carrier = make_pointer_tlv(
        PointerType::Blob,
        &make_pointer_tlv(PointerType::Name, payload),
    );
    let retired_carrier_ptr = vm
        .alloc_input_tlv(&retired_carrier)
        .expect("allocate retired Blob carrier");
    vm.set_register(10, retired_carrier_ptr);
    vm.set_register(11, PointerType::Name as u64);
    assert_eq!(
        host.prepare_syscall(syscalls::SYSCALL_POINTER_FROM_NORITO, &vm),
        Err(VMError::NoritoInvalid)
    );
    assert_eq!(
        host.syscall(syscalls::SYSCALL_POINTER_FROM_NORITO, &mut vm),
        Err(VMError::NoritoInvalid)
    );
    assert_eq!(vm.register(10), retired_carrier_ptr);

    vm.set_register(10, 0);
    vm.set_register(11, 0);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_POINTER_FROM_NORITO, &mut vm),
        Ok(CoreHost::pointer_gas(0))
    );
    assert_eq!(vm.register(10), 0);
}

#[test]
fn json_decode_null_pointer_returns_zero() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(CoreHost::new());
    let program = assemble_program(&[
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            syscalls::SYSCALL_JSON_DECODE as u8,
        ),
        encoding::wide::encode_halt(),
    ]);
    vm.load_program(&program).expect("load program");
    vm.set_register(10, 0);
    vm.run().expect("run");
    assert_eq!(vm.register(10), 0);
}

#[test]
fn json_decode_rejects_retired_blob_payload_forms() {
    let mut host = CoreHost::new();
    let json = Json::from_str_norito(
        r#"{"fastpq_binding":{"verified_effect_type":"aed_to_pkr_settlement"}}"#,
    )
    .expect("json");
    let encoded = norito::to_bytes(&json).expect("encode json");
    for payload in [json.get().as_bytes(), encoded.as_slice()] {
        let mut vm = IVM::new(u64::MAX);
        let ptr = vm
            .alloc_input_tlv(&make_pointer_tlv(PointerType::Blob, payload))
            .expect("allocate retired blob carrier");
        vm.set_register(10, ptr);
        assert_eq!(
            host.syscall(syscalls::SYSCALL_JSON_DECODE, &mut vm),
            Err(VMError::NoritoInvalid)
        );
        assert_eq!(vm.register(10), ptr);
    }
}

#[test]
fn name_decode_null_pointer_returns_zero() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(CoreHost::new());
    let program = assemble_program(&[
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            syscalls::SYSCALL_NAME_DECODE as u8,
        ),
        encoding::wide::encode_halt(),
    ]);
    vm.load_program(&program).expect("load program");
    vm.set_register(10, 0);
    vm.run().expect("run");
    assert_eq!(vm.register(10), 0);
}

#[test]
fn pointer_from_norito_null_pointer_returns_zero() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(CoreHost::new());
    let program = assemble_program(&[
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            syscalls::SYSCALL_POINTER_FROM_NORITO as u8,
        ),
        encoding::wide::encode_halt(),
    ]);
    vm.load_program(&program).expect("load program");
    vm.set_register(10, 0);
    vm.set_register(11, 0);
    vm.run().expect("run");
    assert_eq!(vm.register(10), 0);
}

#[test]
fn input_publish_tlv_null_pointer_is_noop() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(CoreHost::new());
    let ptr = vm.alloc_input_tlv(&make_tlv(b"reuse")).expect("alloc tlv");
    let program = assemble_program(&[
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            syscalls::SYSCALL_INPUT_PUBLISH_TLV as u8,
        ),
        encoding::wide::encode_rr(instruction::wide::arithmetic::XOR, 10, 10, 10),
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            syscalls::SYSCALL_INPUT_PUBLISH_TLV as u8,
        ),
        encoding::wide::encode_halt(),
    ]);
    vm.load_program(&program).expect("load program");
    vm.set_register(10, ptr);
    vm.run().expect("run");
    assert_eq!(vm.register(10), 0);
}

#[test]
fn input_publish_tlv_charges_envelope_bytes() {
    let mut host = CoreHost::new();
    let mut vm = IVM::new(u64::MAX);
    let tlv = make_tlv(b"reuse");
    let ptr = vm.alloc_input_tlv(&tlv).expect("alloc tlv");
    vm.set_register(10, ptr);

    assert_eq!(
        host.syscall(syscalls::SYSCALL_INPUT_PUBLISH_TLV, &mut vm),
        Ok(CoreHost::input_publish_gas(tlv.len()))
    );
}

#[test]
fn json_quantity_getter_accepts_only_canonical_strings() {
    let mut host = CoreHost::new();
    let mut vm = IVM::new(u64::MAX);
    let json = Json::from_str_norito(r#"{"amount":"1.25"}"#).expect("quantity JSON");
    let json_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(
            PointerType::Json,
            &norito::to_bytes(&json).expect("encode JSON"),
        ))
        .expect("allocate JSON");
    let key: Name = "amount".parse().expect("amount key");
    let key_ptr = vm
        .alloc_input_tlv(&make_pointer_tlv(
            PointerType::Name,
            &norito::to_bytes(&key).expect("encode key"),
        ))
        .expect("allocate key");

    for syscall in [
        syscalls::SYSCALL_JSON_GET_QUANTITY,
        syscalls::SYSCALL_JSON_GET_QUANTITY_DIRECT,
    ] {
        vm.set_register(10, json_ptr);
        vm.set_register(11, key_ptr);
        host.syscall(syscall, &mut vm).expect("get quantity");
        let (some, words) = crate::sum::read_words(
            &vm,
            vm.register(10),
            crate::sum::SumLayoutV1::option(1).expect("quantity option layout"),
        )
        .expect("quantity option");
        assert!(some);
        let tlv = vm.validate_tlv(words[0]).expect("quantity TLV");
        assert_eq!(tlv.type_id, PointerType::Quantity);
        let quantity = QuantityValueV1::decode_frame(tlv.payload)
            .expect("decode quantity frame")
            .into_quantity();
        assert_eq!(quantity.to_string(), "1.25");
    }

    for invalid in [
        r#"{"amount":"-1"}"#,
        r#"{"amount":"1.2500"}"#,
        r#"{"amount":1}"#,
    ] {
        let invalid = Json::from_str_norito(invalid).expect("invalid quantity JSON");
        let invalid_ptr = vm
            .alloc_input_tlv(&make_pointer_tlv(
                PointerType::Json,
                &norito::to_bytes(&invalid).expect("encode invalid JSON"),
            ))
            .expect("allocate invalid JSON");
        vm.set_register(10, invalid_ptr);
        vm.set_register(11, key_ptr);
        host.syscall(syscalls::SYSCALL_JSON_GET_QUANTITY, &mut vm)
            .expect("invalid quantity is Option::none");
        assert_eq!(
            crate::sum::read_words(
                &vm,
                vm.register(10),
                crate::sum::SumLayoutV1::option(1).expect("quantity option layout"),
            ),
            Ok((false, vec![]))
        );
    }
}

#[test]
fn alloc_syscall_charges_by_abi_words() {
    let mut host = CoreHost::new();
    let mut vm = IVM::new(u64::MAX);
    vm.set_register(10, 8);

    assert_eq!(host.syscall(syscalls::SYSCALL_ALLOC, &mut vm), Ok(2));
    assert!(vm.register(10) >= Memory::HEAP_START);
}

#[test]
fn mutation_validation_syscalls_charge_nonzero_gas() {
    let mut host = CoreHost::new();
    let mut vm = IVM::new(u64::MAX);
    let account = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::AccountId, b""))
        .expect("alloc account");
    let name = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Name, b"k"))
        .expect("alloc name");
    let json_payload = b"{\"v\":1}";
    let json = vm
        .alloc_input_tlv(&make_pointer_tlv(PointerType::Json, json_payload))
        .expect("alloc json");
    vm.set_register(10, account);
    vm.set_register(11, name);
    vm.set_register(12, json);

    assert_eq!(
        host.syscall(syscalls::SYSCALL_SET_ACCOUNT_DETAIL, &mut vm),
        Ok(CoreHost::mutation_gas(json_payload.len()))
    );
}

#[test]
fn fastpq_batch_requires_entries() {
    let mut host = CoreHost::new();
    let mut vm = IVM::new(1_000);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_TRANSFER_V1_BATCH_BEGIN, &mut vm),
        Ok(gas::G_FASTPQ_BATCH)
    );
    let err = host
        .syscall(syscalls::SYSCALL_TRANSFER_V1_BATCH_END, &mut vm)
        .expect_err("ending empty batch should fail");
    assert!(matches!(err.as_unmetered(), VMError::DecodeError));
    assert_eq!(err.metered_gas(), Some(gas::G_FASTPQ_BATCH));
}

#[test]
fn fastpq_batch_validates_transfer_entries() {
    let mut host = CoreHost::new();
    let mut vm = IVM::new(1_000);
    let from_account = "sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV";
    let from = make_pointer_tlv(PointerType::AccountId, from_account.as_bytes());
    vm.memory.preload_input(0, &from).expect("preload from");
    let to_account = "sorauﾛ1NfｷgﾉﾓﾉBｦKﾌﾘﾒoﾇﾂﾛrG81ﾋjWﾎﾕVncwﾌSｱ3pﾘﾋﾉhUS9Q76";
    let to = make_pointer_tlv(PointerType::AccountId, to_account.as_bytes());
    vm.memory
        .preload_input(from.len() as u64 + 8, &to)
        .expect("preload to");
    let asset = make_pointer_tlv(
        PointerType::AssetDefinitionId,
        b"62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
    );
    vm.memory
        .preload_input(from.len() as u64 + to.len() as u64 + 16, &asset)
        .expect("preload asset");
    let amount_offset = from.len() as u64 + to.len() as u64 + asset.len() as u64 + 24;
    let amount = make_amount_tlv(Quantity::from(10_u64));
    vm.memory
        .preload_input(amount_offset, &amount)
        .expect("preload amount");
    vm.set_register(10, Memory::INPUT_START);
    vm.set_register(11, Memory::INPUT_START + from.len() as u64 + 8);
    vm.set_register(
        12,
        Memory::INPUT_START + from.len() as u64 + to.len() as u64 + 16,
    );
    vm.set_register(13, Memory::INPUT_START + amount_offset);

    assert_eq!(
        host.syscall(syscalls::SYSCALL_TRANSFER_V1_BATCH_BEGIN, &mut vm),
        Ok(gas::G_FASTPQ_BATCH)
    );
    host.syscall(syscalls::SYSCALL_TRANSFER_V1, &mut vm)
        .expect("push entry");
    assert_eq!(
        host.syscall(syscalls::SYSCALL_TRANSFER_V1_BATCH_END, &mut vm),
        Ok(gas::G_FASTPQ_BATCH)
    );
}
