#[test]
fn enforce_zk_envelope_rejects_namespace_and_manifest_replays() {
    let public_inputs = vec![9u8, 8, 7, 6];
    let (mut host, vk_bytes, commitment, schema_hash) =
        dummy_zk_registry_host("ballot", public_inputs.clone());
    let backend = DUMMY_ZK_BACKEND;
    let circuit_id = DUMMY_ZK_CIRCUIT_ID;

    let env = dummy_env(
        circuit_id,
        commitment,
        public_inputs.clone(),
        vec![0xAA; 16],
    );
    assert_eq!(
        host.enforce_zk_envelope(&env, "transfer"),
        Err(ivm::host::ERR_NAMESPACE)
    );

    // Switching the caller manifest also trips the manifest binding.
    let rec = active_vk_record(
        commitment,
        schema_hash,
        backend,
        circuit_id,
        "transfer",
        vk_bytes,
    );
    let mut map = BTreeMap::new();
    map.insert(VerifyingKeyId::new(backend, "vk"), rec);
    host.set_verifying_keys(map).expect("set registry");
    host.set_current_manifest_id(Some("other".to_string()));
    assert_eq!(
        host.enforce_zk_envelope(&env, "transfer"),
        Err(ivm::host::ERR_NAMESPACE)
    );
}

#[test]
fn enforce_zk_envelope_rejects_vk_metadata_mismatch() {
    let public_inputs = vec![1u8, 2, 3, 4];
    let (mut host, _, commitment, _) = dummy_zk_registry_host("transfer", public_inputs.clone());
    let circuit_id = DUMMY_ZK_CIRCUIT_ID;

    // Schema hash mismatch is rejected.
    let env = dummy_env(circuit_id, commitment, vec![5u8, 6, 7, 8], vec![0xAA; 16]);
    assert_eq!(
        host.enforce_zk_envelope(&env, "transfer"),
        Err(ivm::host::ERR_VK_MISMATCH)
    );

    // Unknown vk hash is rejected explicitly.
    let env_bad_vk = dummy_env(
        circuit_id,
        [0xAA; 32],
        public_inputs.clone(),
        vec![0xAA; 16],
    );
    assert_eq!(
        host.enforce_zk_envelope(&env_bad_vk, "transfer"),
        Err(ivm::host::ERR_VK_MISSING)
    );

    host.stark_config.enabled = true;
    let env_bad_backend = mutated_dummy_env(
        circuit_id,
        commitment,
        public_inputs.clone(),
        vec![0xAA; 16],
        |env| env.backend = BackendTag::Stark,
    );
    assert_eq!(
        host.enforce_zk_envelope(&env_bad_backend, "transfer"),
        Err(ivm::host::ERR_BACKEND)
    );

    // Opaque auxiliary metadata is not admitted by the registered-key guard.
    let mut env_aux = ivm::host::decode_canonical_zk_envelope(&dummy_env(
        circuit_id,
        commitment,
        public_inputs.clone(),
        vec![0xAA; 16],
    ))
    .expect("decode dummy envelope");
    env_aux.aux = b"ignored-hint".to_vec();
    let env_aux = norito::to_bytes(&env_aux).expect("encode aux envelope");
    assert_eq!(
        host.enforce_zk_envelope(&env_aux, "transfer"),
        Err(ivm::host::ERR_VK_MISMATCH)
    );

    // Happy-path still succeeds.
    let env_ok = dummy_env(circuit_id, commitment, public_inputs, vec![0xAA; 16]);
    assert!(host.enforce_zk_envelope(&env_ok, "transfer").is_ok());
}

fn core_registry_host() -> CoreHost {
    let mut host = CoreHost::new(fixture_account("alice"));
    host.set_chain_id_bytes(b"chain".to_vec());
    host.set_current_manifest_id(Some("core".to_string()));
    host
}

fn generic_proof_result(host: &mut CoreHost, payload: &[u8]) -> (u64, u64, u64) {
    let mut vm = IVM::new(1_000_000);
    let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, payload);
    vm.set_register(10, pointer);
    let gas = host
        .syscall(ivm_sys::SYSCALL_VERIFY_PROOF, &mut vm)
        .expect("generic verify proof syscall");
    (gas, vm.register(10), vm.register(11))
}

#[test]
fn generic_verify_proof_syscall_reports_registry_precheck_errors() {
    crate::test_alias::ensure();
    let mut host = core_registry_host();

    let payload = dummy_env(
        "halo2/ipa:missing-vk",
        [1u8; 32],
        vec![1u8, 2, 3, 4],
        vec![0xAA; 16],
    );
    let (gas, status, error) = generic_proof_result(&mut host, &payload);
    assert!(gas > 0, "verification prechecks still charge proof gas");
    assert_eq!(status, 0);
    assert_eq!(error, ivm::host::ERR_VK_MISSING);
}

#[test]
fn unaffordable_zk_verification_stops_before_verifier_or_latch_mutation() {
    crate::test_alias::ensure();
    let mut host = CoreHost::new(fixture_account("alice"));
    let code = syscall_then_halt(ivm_sys::SYSCALL_ZK_VERIFY_TRANSFER, "syscall fits");
    let mut vm = IVM::new(20);
    vm.load_program(&build_program(&code, 0))
        .expect("load verifier program");
    let payload_ptr = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        b"intentionally malformed proof envelope",
    );
    vm.set_register(10, payload_ptr);
    vm.set_register(11, 0xfeed);

    let error = vm
        .run_with_host(&mut host)
        .expect_err("proof gas exceeds the pre-debited reserve");

    assert_eq!(error, ivm::VMError::OutOfGas);
    assert_eq!(
        vm.remaining_gas(),
        15,
        "an unaffordable proof reserve must not be partially debited"
    );
    assert_eq!(vm.register(10), payload_ptr);
    assert_eq!(vm.register(11), 0xfeed);
    assert!(host.zk_verified_transfer.is_empty());
    assert!(host.zk_last_env_hash_transfer.is_empty());
}

fn metering_zk_envelope() -> iroha_data_model::zk::OpenVerifyEnvelope {
    ivm::host::decode_canonical_zk_envelope(&dummy_env(
        "halo2/ipa:metering",
        [1u8; 32],
        vec![1, 2, 3, 4],
        vec![0xAA; 16],
    ))
    .expect("decode metering envelope")
}

#[test]
fn zk_verify_batch_quote_and_actual_scale_with_every_proof() {
    crate::test_alias::ensure();
    let envelope = metering_zk_envelope();

    for count in [1_usize, 3] {
        let payload =
            norito::to_bytes(&vec![envelope.clone(); count]).expect("encode metered ZK batch");
        let mut vm = IVM::new(u64::MAX);
        let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
        vm.set_register(10, pointer);
        let mut host = CoreHost::new(fixture_account("alice"));
        let expected_quote = host
            .zk_gas_schedule
            .conservative_batch_gas(count, payload.len());
        let expected_actual = host.zk_gas_schedule.actual_batch_gas(
            count,
            payload.len(),
            u64::try_from(count).expect("bounded count"),
        );

        assert_eq!(
            host.prepare_syscall(ivm_sys::SYSCALL_ZK_VERIFY_BATCH, &vm),
            Ok(expected_quote)
        );
        assert_eq!(
            host.syscall(ivm_sys::SYSCALL_ZK_VERIFY_BATCH, &mut vm),
            Ok(expected_actual)
        );
        assert!(expected_actual < expected_quote);
        assert_eq!(vm.register(11), ivm::host::ERR_VK_MISSING);
    }
}

#[test]
fn unaffordable_zk_batch_stops_before_decode_allocation_or_backend_work() {
    crate::test_alias::ensure();
    let envelope = metering_zk_envelope();
    let payload = norito::to_bytes(&vec![envelope.clone(), envelope]).expect("encode ZK batch");
    let code = syscall_then_halt(ivm_sys::SYSCALL_ZK_VERIFY_BATCH, "syscall fits");
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&build_program(&code, 0))
        .expect("load batch verifier program");
    let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
    vm.set_register(10, pointer);
    vm.set_register(11, 0xfeed);
    vm.set_register(12, 0xbeef);
    let mut host = CoreHost::new(fixture_account("alice"));
    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_ZK_VERIFY_BATCH, &vm)
        .expect("quote bounded ZK batch");
    vm.set_gas_limit(quote);

    assert_eq!(vm.run_with_host(&mut host), Err(ivm::VMError::OutOfGas));
    assert_eq!(vm.register(10), pointer);
    assert_eq!(vm.register(11), 0xfeed);
    assert_eq!(vm.register(12), 0xbeef);
}

#[test]
fn zk_verify_batch_rejects_configured_count_cap_after_metered_prepare() {
    crate::test_alias::ensure();
    let envelope = metering_zk_envelope();
    let payload =
        norito::to_bytes(&vec![envelope.clone(), envelope]).expect("encode over-limit ZK batch");
    let mut vm = IVM::new(u64::MAX);
    let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
    vm.set_register(10, pointer);
    let mut host = CoreHost::new(fixture_account("alice"));
    host.halo2_config.verifier_max_batch = 1;

    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_ZK_VERIFY_BATCH, &vm)
        .expect("count rejection must still reserve gas");
    assert_eq!(
        quote,
        host.zk_gas_schedule
            .conservative_batch_gas(2, payload.len())
    );
    assert_eq!(vm.register(10), pointer);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_ZK_VERIFY_BATCH, &mut vm),
        Ok(quote)
    );
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), ivm::host::ERR_BATCH);
    assert_eq!(vm.register(12), u64::MAX);
}

#[test]
fn generic_verify_proof_syscall_rejects_injected_non_production_vk_snapshot() {
    crate::test_alias::ensure();
    for backend in [
        "halo2/mock",
        "halo2/ipa:production-ready",
        "halo2/unknown-native-v1",
    ] {
        let mut host = core_registry_host();

        let circuit_id = format!("{backend}:rejected-circuit");
        let public_inputs = vec![1u8, 2, 3, 4];
        let vk_bytes = vec![4, 3, 2, 1];
        let commitment = CoreHost::hash_vk_bytes(backend, &vk_bytes);
        let rec = active_vk_record(
            commitment,
            schema_hash(&public_inputs),
            backend,
            &circuit_id,
            "core",
            vk_bytes,
        );
        let record = Arc::new(rec);
        host.verifying_keys
            .insert(VerifyingKeyId::new(backend, "vk"), Arc::clone(&record));
        host.prepared_verifying_keys.insert(
            commitment,
            PreparedVerifyingKey {
                record,
                backend_label: Arc::from(backend),
                ipa_k: None,
            },
        );

        let payload = dummy_env(&circuit_id, commitment, public_inputs, vec![0xAA; 16]);
        let (gas, status, error) = generic_proof_result(&mut host, &payload);
        assert!(
            gas > 0,
            "verification prechecks still charge proof gas for {backend}"
        );
        assert_eq!(status, 0, "case {backend} must fail");
        assert_eq!(
            error,
            ivm::host::ERR_BACKEND,
            "case {backend} must fail as backend admission"
        );
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn zk_verify_batch_accepts_stark_registry_bound_envelope() {
    crate::test_alias::ensure();
    let mut host = core_registry_host();
    let mut stark_cfg = iroha_config::parameters::actual::Stark::default();
    stark_cfg.enabled = true;
    host.set_stark_config(&stark_cfg);

    let backend = "stark/fri/sha256-goldilocks";
    let circuit_id = "stark/fri/sha256-goldilocks:ivm-syscall";
    let vk_payload = crate::zk_stark::StarkFriVerifyingKeyV1 {
        version: 1,
        circuit_id: circuit_id.to_string(),
        n_log2: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
        blowup_log2: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_BLOWUP_LOG2,
        fold_arity: 2,
        queries: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_QUERIES,
        merkle_arity: 2,
        hash_fn: crate::zk_stark::STARK_HASH_SHA256_V1,
    };
    let vk_bytes = norito::to_bytes(&vk_payload).expect("encode STARK vk");
    let vk_box = VerifyingKeyBox::new(backend.into(), vk_bytes.clone());
    let schema_descriptor = b"ivm-syscall-schema-v1";
    let proof = crate::zk::prove_stark_fri_open_verify_envelope(
        backend,
        circuit_id,
        &vk_box,
        schema_descriptor,
        vec![vec![[7u8; 32]]],
    )
    .expect("prove STARK envelope");
    let env =
        ivm::host::decode_canonical_zk_envelope(&proof.bytes).expect("decode OpenVerifyEnvelope");

    let commitment = crate::zk::hash_vk(&vk_box);
    let rec = active_vk_record(
        commitment,
        schema_hash(schema_descriptor),
        backend,
        circuit_id,
        "transfer",
        vk_bytes,
    );
    let mut map = BTreeMap::new();
    map.insert(VerifyingKeyId::new(backend, "vk_stark"), rec);
    host.set_verifying_keys(map).expect("set registry");

    let payload = norito::to_bytes(&vec![env]).expect("encode batch");
    let mut vm = IVM::new(50_000_000);
    let tlv = make_tlv(PointerType::NoritoBytes as u16, &payload);
    let ptr = vm
        .alloc_heap(tlv.len() as u64)
        .expect("allocate STARK batch TLV");
    vm.store_bytes(ptr, &tlv).expect("store STARK batch TLV");
    vm.set_register(10, ptr);

    host.syscall(ivm_sys::SYSCALL_ZK_VERIFY_BATCH, &mut vm)
        .expect("batch verify");
    let out_ptr = vm.register(10);
    let tlv = vm.memory.validate_tlv(out_ptr).expect("output tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let statuses: Vec<u8> = norito::decode_from_bytes(tlv.payload).expect("decode statuses");
    assert_eq!(statuses, vec![1]);
    assert_eq!(vm.register(11), 0);
    assert_eq!(vm.register(12), u64::MAX);
}

fn run_zk_batch(host: &mut CoreHost, payload: &[u8]) -> (Vec<u8>, u64, u64) {
    let mut vm = IVM::new(1_000_000);
    let ptr = store_tlv(&mut vm, PointerType::NoritoBytes, payload);
    vm.set_register(10, ptr);
    host.syscall(ivm_sys::SYSCALL_ZK_VERIFY_BATCH, &mut vm)
        .expect("batch verify");
    let tlv = vm.memory.validate_tlv(vm.register(10)).expect("output tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let statuses = norito::decode_from_bytes(tlv.payload).expect("decode statuses");
    (statuses, vm.register(11), vm.register(12))
}

#[cfg(feature = "zk-halo2-ipa")]
#[test]
fn zk_verify_batch_returns_statuses_with_registry_binding() {
    crate::test_alias::ensure();
    let mut host = core_registry_host();
    enable_halo2_batch_verifier(&mut host, 8, 18);

    let env_ok = registered_halo2_batch_fixture(&mut host, "halo2/ipa:tiny-add-public", "transfer");
    assert!(
        !env_ok.public_inputs.is_empty(),
        "fixture circuit must expose public inputs for schema mismatch coverage"
    );
    let mut env_bad = env_ok.clone();
    env_bad.public_inputs[0] ^= 0x01;
    let payload = norito::to_bytes(&vec![env_ok, env_bad]).expect("encode batch");

    let (statuses, first_error, first_index) = run_zk_batch(&mut host, &payload);
    assert_eq!(statuses, vec![1, 0]);
    assert_eq!(first_error, ivm::host::ERR_VK_MISMATCH);
    assert_eq!(first_index, 1);
}

#[cfg(feature = "zk-halo2-ipa")]
#[test]
fn zk_verify_batch_reports_backend_verifier_failure_after_prechecks() {
    crate::test_alias::ensure();
    let mut host = core_registry_host();
    enable_halo2_batch_verifier(&mut host, 8, 18);

    let env_ok = registered_halo2_batch_fixture(&mut host, "halo2/ipa:tiny-add-public", "transfer");
    let mut env_bad = env_ok.clone();
    let last = env_bad
        .proof_bytes
        .last_mut()
        .expect("fixture proof bytes must not be empty");
    *last ^= 0x01;
    let payload = norito::to_bytes(&vec![env_ok, env_bad]).expect("encode batch");

    let (statuses, first_error, first_index) = run_zk_batch(&mut host, &payload);
    assert_eq!(statuses, vec![1, 0]);
    assert_eq!(first_error, ivm::host::ERR_VERIFY);
    assert_eq!(first_index, 1);
}

#[test]
fn zk_verify_batch_reports_first_error_for_dummy_payloads() {
    let public_inputs = vec![3u8, 1, 4, 1, 5, 9];
    let (mut host, _, commitment, _) = dummy_zk_registry_host("transfer", public_inputs.clone());

    let env_bytes = dummy_env(
        DUMMY_ZK_CIRCUIT_ID,
        commitment,
        public_inputs,
        vec![0xAA; 16],
    );
    let env = ivm::host::decode_canonical_zk_envelope(&env_bytes).expect("decode envelope");
    let payload = norito::to_bytes(&vec![env]).expect("encode batch");

    let (statuses, first_error, first_index) = run_zk_batch(&mut host, &payload);
    assert_eq!(statuses, vec![0]);
    assert_eq!(first_error, ivm::host::ERR_VERIFY);
    assert_eq!(first_index, 0);
}

#[test]
fn input_publish_tlv_is_forwarded_to_default_host() {
    crate::test_alias::ensure();
    // Build a minimal program that calls INPUT_PUBLISH_TLV and then HALT
    let mut vm = IVM::new(10_000);
    let owner: AccountId = fixture_account("alice");
    vm.set_host(CoreHost::with_accounts(
        owner.clone(),
        Arc::new(vec![owner.clone()]),
    ));
    let code = syscall_then_halt(ivm_sys::SYSCALL_INPUT_PUBLISH_TLV, "syscall id fits in u8");
    let program = build_program(&code, 0);
    vm.load_program(&program).unwrap();

    // Prepare a TLV in INPUT region and set x10 to its pointer (source)
    let payload = b"hello".to_vec();
    let mut tlv = Vec::new();
    tlv.extend_from_slice(&0x0006u16.to_be_bytes()); // PointerType::Blob
    tlv.push(1); // version
    let payload_len = u32::try_from(payload.len()).expect("payload length must fit into u32");
    tlv.extend_from_slice(&payload_len.to_be_bytes());
    tlv.extend_from_slice(&payload);
    let h: [u8; 32] = iroha_crypto::Hash::new(&payload).into();
    tlv.extend_from_slice(&h);
    let src_off = 256u64;
    vm.memory
        .preload_input(src_off, &tlv)
        .expect("preload input");
    let src_ptr = ivm::Memory::INPUT_START + src_off;
    vm.set_register(10, src_ptr);

    // Run: CoreHost should forward to DefaultHost and copy TLV, returning new INPUT pointer
    vm.run().expect("syscall ok");
    let dst_ptr = vm.register(10);
    assert!(dst_ptr >= ivm::Memory::INPUT_START);
    // Validate the copied TLV
    let v = vm
        .memory
        .validate_tlv(dst_ptr)
        .expect("validate copied tlv");
    assert_eq!(v.type_id, ivm::PointerType::Blob);
    assert_eq!(v.payload, payload.as_slice());
}

fn assert_blob_public_input(
    mut host: CoreHost,
    name: &Name,
    payload: &[u8],
    tlv_len: usize,
    quote_message: &str,
) {
    let mut vm = IVM::new(10_000);
    let name_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(name));
    vm.set_register(10, name_ptr);
    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_GET_PUBLIC_INPUT, &vm)
        .expect(quote_message);
    let gas = host
        .syscall(ivm_sys::SYSCALL_GET_PUBLIC_INPUT, &mut vm)
        .expect("public input syscall");
    let out_tlv = vm.memory.validate_tlv(vm.register(10)).expect("output tlv");
    assert_eq!(out_tlv.type_id, PointerType::Blob);
    assert_eq!(out_tlv.payload, payload);
    let expected_gas = PUBLIC_INPUT_GAS_BASE_DEFAULT.saturating_add(
        PUBLIC_INPUT_GAS_PER_BYTE_DEFAULT
            .saturating_mul(u64::try_from(tlv_len).unwrap_or(u64::MAX)),
    );
    assert_eq!(gas, expected_gas);
    assert_eq!(quote, vm.remaining_gas());
    assert!(gas <= quote);
}

fn public_input_parameters(name: &Name, pointer_type: PointerType, tlv: &[u8]) -> Parameters {
    let entry = norito::json::object([
        ("name", norito::json::Value::from(name.as_ref())),
        (
            "type_id",
            norito::json::Value::from(u64::from(pointer_type as u16)),
        ),
        ("tlv_hex", norito::json::Value::from(hex::encode(tlv))),
    ])
    .expect("registry entry");
    let registry = norito::json::Value::Array(vec![entry]);
    let custom = CustomParameter::new(ivm_metadata::public_inputs_id(), Json::from(registry));
    let mut parameters = Parameters::default();
    parameters.set_parameter(Parameter::Custom(custom));
    parameters
}

#[test]
fn get_public_input_uses_wsv_registry_and_charges_gas() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let name: Name = "pub_key".parse().unwrap();
    let payload = b"hello".to_vec();
    let tlv = make_tlv(PointerType::Blob as u16, &payload);
    let params = public_input_parameters(&name, PointerType::Blob, &tlv);

    let mut host = CoreHost::new(authority);
    host.set_public_inputs_from_parameters(&params);
    assert_blob_public_input(host, &name, &payload, tlv.len(), "quote public input");
}

#[test]
fn get_public_input_uses_programmatic_setters() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let name: Name = "pub_key".parse().unwrap();
    let payload = b"hello".to_vec();
    let tlv = make_tlv(PointerType::Blob as u16, &payload);
    let mut inputs = BTreeMap::new();
    inputs.insert(name.clone(), tlv.clone());

    let host = CoreHost::new(authority).with_public_inputs(inputs);
    assert_blob_public_input(
        host,
        &name,
        &payload,
        tlv.len(),
        "quote programmatic public input",
    );
}

#[test]
fn get_public_input_exposes_trigger_event_args() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let args = Json::from(norito::json!({
        "kind": "asset_change",
        "amount_i64": 10
    }));
    let mut host = CoreHost::with_accounts_and_args(
        authority.clone(),
        Arc::new(vec![authority]),
        args.clone(),
    );
    let mut vm = IVM::new(10_000);
    let name: Name = TRIGGER_EVENT_PUBLIC_INPUT_KEY.parse().unwrap();
    let name_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&name));
    vm.set_register(10, name_ptr);

    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_GET_PUBLIC_INPUT, &vm)
        .expect("quote trigger event public input");
    let gas = host
        .syscall(ivm_sys::SYSCALL_GET_PUBLIC_INPUT, &mut vm)
        .expect("public input syscall");
    let out_ptr = vm.register(10);
    let out_tlv = vm.memory.validate_tlv(out_ptr).expect("output tlv");
    assert_eq!(out_tlv.type_id, PointerType::Json);
    let decoded: Json = norito::decode_from_bytes(out_tlv.payload).expect("decode json");
    assert_eq!(decoded, args);

    let expected_tlv = make_tlv(PointerType::Json as u16, &norito_blob(&decoded));
    let expected_gas = PUBLIC_INPUT_GAS_BASE_DEFAULT.saturating_add(
        PUBLIC_INPUT_GAS_PER_BYTE_DEFAULT
            .saturating_mul(u64::try_from(expected_tlv.len()).unwrap_or(u64::MAX)),
    );
    assert_eq!(gas, expected_gas);
    assert_eq!(quote, vm.remaining_gas());
    assert!(gas <= quote);
}

#[test]
#[cfg(debug_assertions)]
fn prepared_public_arguments_decode_once_and_reject_pointer_substitution() {
    crate::test_alias::ensure();
    let compiler =
        ivm::KotodamaCompiler::new_with_options(ivm::kotodama::compiler::CompilerOptions {
            mode: ivm::kotodama::compiler::CompilerMode::Production,
            ..ivm::kotodama::compiler::CompilerOptions::default()
        });
    let (program, _) = compiler
        .compile_source_with_manifest(include_str!(
            "../../../../../../../fixtures/kotodama/ivm_host/prepared_arguments_1dda2e88.ko"
        ))
        .expect("compile parameterized contract");
    let metadata = ivm::ProgramMetadata::parse(&program).expect("parse contract metadata");
    let schema = metadata
        .contract_interface
        .as_ref()
        .expect("contract interface")
        .entrypoints
        .iter()
        .find(|entrypoint| entrypoint.name == "invoke")
        .and_then(|entrypoint| entrypoint.argument_schema.as_ref())
        .expect("argument schema");
    let canonical = ivm::encode_argument_record_from_json(
        schema,
        &Json::from(norito::json!({"count": "7", "label": "ready"})),
    )
    .expect("encode arguments");
    ivm::reset_argument_record_decode_count();
    let prepared =
        ivm::prepare_argument_record_with_gas_limit(schema, Arc::from(canonical), u64::MAX)
            .expect("prepare arguments");

    let authority: AccountId = fixture_account("alice");
    let mut adversarial_host = CoreHost::with_accounts_and_argument_record(
        authority.clone(),
        Arc::new(vec![authority.clone()]),
        Some(prepared.clone()),
    );
    let name: Name = TRIGGER_EVENT_PUBLIC_INPUT_KEY.parse().expect("input name");
    let mut adversarial_vm = IVM::new(100_000);
    prepared
        .precharge_vm(&mut adversarial_vm)
        .expect("precharge prepared arguments");
    let name_ptr = store_tlv(&mut adversarial_vm, PointerType::Name, &norito_blob(&name));
    adversarial_vm.set_register(10, name_ptr);
    adversarial_host
        .syscall(ivm_sys::SYSCALL_GET_PUBLIC_INPUT, &mut adversarial_vm)
        .expect("get host-bound argument capability");
    let issued_record_pointer = adversarial_vm.register(10);
    assert_eq!(
        adversarial_vm
            .memory
            .validate_tlv(issued_record_pointer)
            .expect("argument binding TLV")
            .payload,
        prepared.binding_bytes(),
        "the signed record stays host-owned instead of consuming the VM input arena"
    );
    let substituted_record_pointer = store_tlv(
        &mut adversarial_vm,
        PointerType::NoritoBytes,
        prepared.canonical_bytes(),
    );
    let schema_pointer = store_tlv(
        &mut adversarial_vm,
        PointerType::NoritoBytes,
        prepared.schema_bytes(),
    );
    adversarial_vm.set_register(10, substituted_record_pointer);
    adversarial_vm.set_register(11, schema_pointer);
    assert!(matches!(
        adversarial_host.prepare_syscall(ivm_sys::SYSCALL_DECODE_ARGUMENT_RECORD, &adversarial_vm),
        Err(VMError::DecodeError)
    ));
    assert_ne!(issued_record_pointer, substituted_record_pointer);

    let mut host = CoreHost::with_accounts_and_argument_record(
        authority.clone(),
        Arc::new(vec![authority]),
        Some(prepared.clone()),
    );
    let mut vm = IVM::new(100_000);
    let name_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&name));
    let schema_pointer = store_tlv(&mut vm, PointerType::NoritoBytes, prepared.schema_bytes());
    let code = [
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            u8::try_from(ivm_sys::SYSCALL_GET_PUBLIC_INPUT).expect("syscall id fits in u8"),
        )
        .to_le_bytes(),
        encoding::wide::encode_syscallx(ivm_sys::SYSCALL_DECODE_ARGUMENT_RECORD).to_le_bytes(),
        encoding::wide::encode_halt().to_le_bytes(),
    ]
    .concat();
    vm.load_program(&build_program(&code, 0))
        .expect("load argument wrapper program");
    vm.set_register(10, name_ptr);
    vm.set_register(11, schema_pointer);
    prepared
        .precharge_vm(&mut vm)
        .expect("precharge prepared arguments");
    vm.run_with_host(&mut host)
        .expect("guest wrapper must use the prepared decode path");

    assert_eq!(ivm::argument_record_decode_count(), 1);
    let table = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("ABI word table");
    assert_eq!(table.type_id, PointerType::Blob);
    assert_eq!(table.payload.len(), 1 + 2 * core::mem::size_of::<u64>());
}

#[test]
#[cfg(debug_assertions)]
fn compiled_wrapper_accepts_exact_argument_record_cap_and_preflights_heap() {
    use iroha_data_model::smart_contract::entrypoint::{
        EntrypointArgumentRecordV1, EntrypointValueAtomV1, MAX_ENTRYPOINT_ARGUMENT_RECORD_BYTES,
        entrypoint_argument_schema_hash_v1,
    };

    crate::test_alias::ensure();
    let (program, _) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(include_str!(
            "../../../../../../../fixtures/kotodama/ivm_host/prepared_boundary_arguments_b9c24dd0.ko"
        ))
        .expect("compile bytes-parameter contract");
    let metadata = ivm::ProgramMetadata::parse(&program).expect("parse contract metadata");
    let descriptor = metadata
        .contract_interface
        .as_ref()
        .expect("contract interface")
        .entrypoints
        .iter()
        .find(|entrypoint| entrypoint.name == "invoke")
        .expect("invoke entrypoint");
    let schema = descriptor
        .argument_schema
        .as_ref()
        .expect("argument schema");
    let schema_bytes = norito::to_bytes(schema).expect("encode argument schema");
    let schema_hash = entrypoint_argument_schema_hash_v1(&schema_bytes);
    let small_payload = b"fits-input";
    let small_envelope = make_tlv(PointerType::Blob as u16, small_payload);
    let mut large_payload_len = MAX_ENTRYPOINT_ARGUMENT_RECORD_BYTES.saturating_sub(512);
    let mut large_payload = Vec::new();
    let mut large_envelope_len = 0;
    let mut canonical = Vec::new();
    for _ in 0..8 {
        large_payload = vec![0x5a; large_payload_len];
        let large_envelope = make_tlv(PointerType::Blob as u16, &large_payload);
        large_envelope_len = large_envelope.len();
        canonical = norito::to_bytes(&EntrypointArgumentRecordV1 {
            schema_hash,
            atoms: vec![
                EntrypointValueAtomV1::Pointer(small_envelope.clone()),
                EntrypointValueAtomV1::Pointer(large_envelope),
            ],
        })
        .expect("encode exact-bound argument record");
        match canonical.len().cmp(&MAX_ENTRYPOINT_ARGUMENT_RECORD_BYTES) {
            core::cmp::Ordering::Equal => break,
            core::cmp::Ordering::Less => {
                large_payload_len = large_payload_len
                    .saturating_add(MAX_ENTRYPOINT_ARGUMENT_RECORD_BYTES - canonical.len());
            }
            core::cmp::Ordering::Greater => {
                large_payload_len = large_payload_len
                    .saturating_sub(canonical.len() - MAX_ENTRYPOINT_ARGUMENT_RECORD_BYTES);
            }
        }
    }
    assert_eq!(
        canonical.len(),
        MAX_ENTRYPOINT_ARGUMENT_RECORD_BYTES,
        "the CoreHost fixture must exercise the inclusive signed wire boundary"
    );

    ivm::reset_argument_record_decode_count();
    let prepared =
        ivm::prepare_argument_record_with_gas_limit(schema, Arc::from(canonical), u64::MAX)
            .expect("prepare the exact-cap record with the gas-aware boundary");
    assert_eq!(
        prepared.canonical_bytes().len(),
        MAX_ENTRYPOINT_ARGUMENT_RECORD_BYTES
    );

    let entrypoint_pc =
        u64::try_from(metadata.prefix_len()).expect("prefix fits u64") + descriptor.entry_pc;
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::with_accounts_and_argument_record(
        authority.clone(),
        Arc::new(vec![authority.clone()]),
        Some(prepared.clone()),
    );
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&program).expect("load compiled contract");
    vm.set_register(1, vm.memory.code_len());
    vm.set_program_counter(entrypoint_pc)
        .expect("select compiled invoke wrapper");
    prepared
        .precharge_vm(&mut vm)
        .expect("precharge exact-cap prepared arguments");
    vm.run_with_host(&mut host)
        .expect("compiled wrapper must admit the inclusive record cap");

    assert_eq!(ivm::argument_record_decode_count(), 1);
    let payload_pointer = vm.register(10);
    assert!(
        (ivm::Memory::HEAP_START..ivm::Memory::INPUT_START).contains(&payload_pointer),
        "the decoded bytes pointer must be owned HEAP"
    );
    let payload = vm
        .validate_tlv(payload_pointer)
        .expect("owned decoded bytes TLV");
    assert_eq!(payload.type_id, PointerType::Blob);
    assert_eq!(payload.payload.len(), large_payload.len());
    assert!(payload.payload.iter().all(|byte| *byte == 0x5a));

    let exact_heap_bytes = u64::try_from(large_envelope_len)
        .expect("bounded Blob envelope length")
        .checked_add(7)
        .expect("bounded aligned Blob envelope length")
        & !7;
    let mut constrained_host = CoreHost::with_accounts_and_argument_record(
        authority.clone(),
        Arc::new(vec![authority]),
        Some(prepared.clone()),
    );
    let mut constrained_vm = IVM::new(u64::MAX);
    constrained_vm
        .load_program(&program)
        .expect("load constrained compiled contract");
    constrained_vm.set_register(1, constrained_vm.memory.code_len());
    constrained_vm
        .set_program_counter(entrypoint_pc)
        .expect("select constrained invoke wrapper");
    constrained_vm
        .memory
        .set_heap_limit(exact_heap_bytes - 1)
        .expect("constrain HEAP by one byte");
    prepared
        .precharge_vm(&mut constrained_vm)
        .expect("precharge constrained prepared arguments");

    assert_eq!(
        constrained_vm.run_with_host(&mut constrained_host),
        Err(VMError::OutOfMemory)
    );
    assert_eq!(ivm::argument_record_decode_count(), 1);
    let binding_pointer = constrained_vm.register(10);
    let trigger_event_name: Name = TRIGGER_EVENT_PUBLIC_INPUT_KEY
        .parse()
        .expect("trigger event public-input name");
    let published_name_envelope_len =
        make_tlv(PointerType::Name as u16, &norito_blob(&trigger_event_name)).len();
    let published_name_input_bytes = u64::try_from(published_name_envelope_len)
        .expect("bounded published Name envelope length")
        .checked_add(7)
        .expect("bounded aligned published Name envelope length")
        & !7;
    assert_eq!(
        binding_pointer,
        ivm::Memory::INPUT_START
            .checked_add(published_name_input_bytes)
            .expect("published Name and binding pointer fit INPUT"),
        "the compiler wrapper publishes the public-input Name before the host binding"
    );
    assert_eq!(
        constrained_vm
            .memory
            .validate_tlv(binding_pointer)
            .expect("host-issued argument binding")
            .payload,
        prepared.binding_bytes()
    );
    assert!(
        constrained_vm.register(11) < constrained_vm.memory.code_len(),
        "the compiled wrapper must supply its schema from validated program data"
    );
    assert_eq!(
        constrained_vm
            .alloc_heap(1)
            .expect("failed preflight must leave HEAP untouched"),
        ivm::Memory::HEAP_START
    );
    let binding_envelope_len =
        make_tlv(PointerType::NoritoBytes as u16, prepared.binding_bytes()).len();
    let expected_next_input = binding_pointer
        .checked_add(u64::try_from(binding_envelope_len).expect("bounded binding envelope length"))
        .expect("bounded binding end")
        .checked_add(7)
        .expect("bounded aligned binding end")
        & !7;
    assert_eq!(
        store_tlv(
            &mut constrained_vm,
            PointerType::Blob,
            b"after-materialization-preflight",
        ),
        expected_next_input,
        "failed materialization preflight must not consume INPUT for the small bytes value"
    );
}

#[test]
fn get_public_input_missing_name_is_error() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let name: Name = "missing".parse().unwrap();
    let mut host = CoreHost::new(authority);
    let mut vm = IVM::new(10_000);
    let name_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&name));
    vm.set_register(10, name_ptr);

    assert_eq!(
        host.prepare_syscall(ivm_sys::SYSCALL_GET_PUBLIC_INPUT, &vm),
        Ok(vm.remaining_gas())
    );
    let err = host
        .syscall(ivm_sys::SYSCALL_GET_PUBLIC_INPUT, &mut vm)
        .expect_err("missing name should error");
    assert!(matches!(err, VMError::PermissionDenied));
}

#[test]
fn get_public_input_preflights_exact_gas_before_guest_output() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let name: Name = "large_public_input".parse().expect("public input name");
    let tlv = make_tlv(PointerType::Blob as u16, &[0xabu8; 128]);
    let mut inputs = BTreeMap::new();
    inputs.insert(name.clone(), tlv);
    let mut host = CoreHost::new(authority).with_public_inputs(inputs);

    let mut vm = IVM::new(u64::MAX);
    let name_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&name));
    let code = syscall_then_halt(ivm_sys::SYSCALL_GET_PUBLIC_INPUT, "syscall id fits in u8");
    vm.load_program(&build_program(&code, 0))
        .expect("load public-input program");
    vm.set_register(10, name_ptr);
    vm.set_register(11, 0xfeed);
    vm.set_gas_limit(20);

    let error = vm
        .run_with_host(&mut host)
        .expect_err("public input response exceeds the syscall reserve");

    assert_eq!(error, ivm::VMError::OutOfGas);
    assert_eq!(vm.remaining_gas(), 0);
    assert_eq!(vm.register(10), name_ptr, "must not allocate guest output");
    assert_eq!(vm.register(11), 0xfeed, "must not mutate output registers");
}

#[test]
fn get_public_input_rejects_registry_type_mismatch() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let name: Name = "pub_key".parse().unwrap();
    let payload = b"hello".to_vec();
    let tlv = make_tlv(PointerType::Blob as u16, &payload);
    let params = public_input_parameters(&name, PointerType::Name, &tlv);

    let mut host = CoreHost::new(authority);
    host.set_public_inputs_from_parameters(&params);
    assert!(host.public_inputs.is_empty());

    let mut vm = IVM::new(10_000);
    let name_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&name));
    vm.set_register(10, name_ptr);
    let err = host
        .syscall(ivm_sys::SYSCALL_GET_PUBLIC_INPUT, &mut vm)
        .expect_err("mismatched registry entry should error");
    assert!(matches!(err, VMError::PermissionDenied));
}

// Keep pointer-ABI boundary checks together so host runtime code remains auditable.
