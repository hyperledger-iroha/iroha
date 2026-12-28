// Local decoder refusals in CoreHost syscalls.
//
// A node that cannot finish a decode for its own resource reasons (its allocator, or an enclosing
// decode budget) has no verdict on the bytes. The syscall must defer, so block production and
// validation retry the same block, while bytes that are not the expected value still trap
// identically on every node. A zero-allocation enclosing decode scope stands in for the node that
// cannot allocate; the same bytes outside the scope are the completed verdict. Every refusal is
// classified inside the scope, as the host does.

const LOCAL_REFUSAL_MALFORMED: &[u8] = b"not a norito frame";
const LOCAL_REFUSAL_LABEL: &str = "local_refusal_label_longer_than_inline_name_storage";

fn refuse_decode<R>(attempt: impl FnOnce() -> R) -> R {
    norito::core::with_decode_limits_scope(
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
        attempt,
    )
}

#[track_caller]
fn assert_local_refusal_defers<T>(result: Result<T, ivm::VMError>) {
    match result {
        Err(error @ ivm::VMError::Deferred(_)) => {
            assert_eq!(error.fault_kind(), None);
            assert_eq!(error.metered_gas(), None);
            assert!(matches!(
                crate::execution_attempt::vm_attempt_error_with_rejection(error, |_| ()),
                crate::execution_attempt::ExecutionAttemptError::Deferred(_)
            ));
        }
        Err(error) => panic!("a local decoder refusal became a deterministic trap: {error:?}"),
        Ok(_) => panic!("the decode completed inside the refusal scope"),
    }
}

macro_rules! assert_completed_trap {
    ($result:expr, $trap:pat) => {
        match $result {
            Err(error) => assert!(
                matches!(error.as_unmetered(), VmErrorRef::Trap($trap)),
                "expected {} on every node, got {error:?}",
                stringify!($trap)
            ),
            Ok(_) => panic!("bytes that are not the expected value decoded"),
        }
    };
}

fn local_refusal_domain() -> DomainId {
    DomainId::try_new(LOCAL_REFUSAL_LABEL, "universal").expect("fixture domain")
}

fn local_refusal_name() -> Name {
    LOCAL_REFUSAL_LABEL.parse().expect("fixture name")
}

fn local_refusal_json_value<T: norito::json::JsonSerialize>(value: &T) -> norito::json::Value {
    norito::json::to_value(value).expect("fixture JSON value")
}

#[test]
fn local_refusal_helpers_keep_refusals_apart_from_verdicts() {
    use super::decode_refusal::{json_failure, json_reading, norito_failure, norito_reading};
    let label = LOCAL_REFUSAL_LABEL.to_owned();
    let framed = norito_blob(&label);
    assert_local_refusal_defers(refuse_decode(|| {
        decode_canonical_norito::<String>(&framed)
            .map_err(ivm::error::trap_unless_deferred(VmTrap::NoritoInvalid))
    }));
    assert_completed_trap!(
        decode_canonical_norito::<String>(LOCAL_REFUSAL_MALFORMED)
            .map_err(ivm::error::trap_unless_deferred(VmTrap::NoritoInvalid)),
        VmTrap::NoritoInvalid
    );

    let text = Json::new(label.clone());
    let number = Json::new(5_u32);
    assert_local_refusal_defers(refuse_decode(|| {
        text.try_into_any_norito::<String>()
            .map_err(norito_failure(VmTrap::DecodeError))
    }));
    assert_completed_trap!(
        number
            .try_into_any_norito::<String>()
            .map_err(norito_failure(VmTrap::DecodeError)),
        VmTrap::DecodeError
    );
    assert_local_refusal_defers(refuse_decode(|| {
        norito_reading(text.try_into_any_norito::<String>())
    }));
    assert!(matches!(
        norito_reading(number.try_into_any_norito::<String>()),
        Ok(None)
    ));
    assert!(matches!(
        norito_reading(text.try_into_any_norito::<String>()),
        Ok(Some(ref decoded)) if *decoded == label
    ));

    let value = local_refusal_json_value(&label);
    let numeric = local_refusal_json_value(&5_u32);
    assert_local_refusal_defers(refuse_decode(|| {
        json::from_value::<String>(value.clone()).map_err(json_failure(VmTrap::DecodeError))
    }));
    assert_completed_trap!(
        json::from_value::<String>(numeric.clone()).map_err(json_failure(VmTrap::DecodeError)),
        VmTrap::DecodeError
    );
    assert_local_refusal_defers(refuse_decode(|| {
        json_reading(json::from_value::<String>(value.clone()))
    }));
    assert!(matches!(
        json_reading(json::from_value::<String>(numeric)),
        Ok(None)
    ));
    assert!(matches!(
        json_reading(json::from_value::<String>(value)),
        Ok(Some(ref decoded)) if *decoded == label
    ));
}

#[test]
fn local_refusal_decode_tlv_typed_defers() {
    let domain = local_refusal_domain();
    let mut vm = IVM::new(u64::MAX);
    let pointer = store_tlv(&mut vm, PointerType::DomainId, &norito_blob(&domain));
    let decoded: DomainId =
        CoreHost::decode_tlv_typed(&vm, pointer, PointerType::DomainId).expect("complete decode");
    assert_eq!(decoded, domain);
    assert_local_refusal_defers(refuse_decode(|| {
        CoreHost::decode_tlv_typed::<DomainId>(&vm, pointer, PointerType::DomainId)
    }));
    let malformed = store_tlv(&mut vm, PointerType::DomainId, LOCAL_REFUSAL_MALFORMED);
    assert_completed_trap!(
        CoreHost::decode_tlv_typed::<DomainId>(&vm, malformed, PointerType::DomainId),
        VmTrap::DecodeError
    );
}

#[test]
fn local_refusal_register_domain_syscall_defers_without_queueing() {
    let mut host = CoreHost::new(fixture_account("alice"));
    let mut vm = IVM::new(u64::MAX);
    let pointer = store_tlv(
        &mut vm,
        PointerType::DomainId,
        &norito_blob(&local_refusal_domain()),
    );
    vm.set_register(10, pointer);
    assert_local_refusal_defers(refuse_decode(|| {
        host.syscall(ivm_sys::SYSCALL_REGISTER_DOMAIN, &mut vm)
    }));
    assert!(host.queued.is_empty());
    let malformed = store_tlv(&mut vm, PointerType::DomainId, LOCAL_REFUSAL_MALFORMED);
    vm.set_register(10, malformed);
    for attempt in [false, true] {
        let result = if attempt {
            refuse_decode(|| host.syscall(ivm_sys::SYSCALL_REGISTER_DOMAIN, &mut vm))
        } else {
            host.syscall(ivm_sys::SYSCALL_REGISTER_DOMAIN, &mut vm)
        };
        assert_completed_trap!(result, VmTrap::DecodeError);
    }
    assert!(host.queued.is_empty());
}

#[test]
fn local_refusal_core_query_account_filter_decode_defers() {
    let mut vm = IVM::new(u64::MAX);
    let pointer = store_tlv(
        &mut vm,
        PointerType::AccountId,
        &norito::encode_canonical(&fixture_account("alice")).unwrap(),
    );
    assert!(CoreQueryAccountFilter::decode(&vm, pointer).is_ok());
    // The fixed-size ID is a counted byte sequence even when its decode borrows the bytes.
    let limits = norito::core::DecodeLimits::new(0, usize::MAX, usize::MAX, usize::MAX, usize::MAX);
    assert_local_refusal_defers(norito::core::with_decode_limits_scope(limits, || {
        CoreQueryAccountFilter::decode(&vm, pointer)
    }));
    let malformed = store_tlv(&mut vm, PointerType::AccountId, LOCAL_REFUSAL_MALFORMED);
    assert_completed_trap!(
        CoreQueryAccountFilter::decode(&vm, malformed),
        VmTrap::DecodeError
    );
}

#[test]
fn local_refusal_decode_query_key_defers() {
    let name = local_refusal_name();
    let mut vm = IVM::new(u64::MAX);
    let pointer = store_tlv(&mut vm, PointerType::Name, &norito_blob(&name));
    let decoded: Name =
        CoreHost::decode_query_key(&vm, pointer, PointerType::Name).expect("complete decode");
    assert_eq!(decoded, name);
    assert_local_refusal_defers(refuse_decode(|| {
        CoreHost::decode_query_key::<Name>(&vm, pointer, PointerType::Name)
    }));
    let malformed = store_tlv(&mut vm, PointerType::Name, LOCAL_REFUSAL_MALFORMED);
    assert_completed_trap!(
        CoreHost::decode_query_key::<Name>(&vm, malformed, PointerType::Name),
        VmTrap::DecodeError
    );
}

#[test]
fn local_refusal_decode_contract_instance_lookup_defers_for_both_forms() {
    let address = ContractAddress::derive(
        &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .expect("canonical test network id"),
        &fixture_account("alice"),
        1,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive test contract address");
    let mut vm = IVM::new(u64::MAX);
    let by_address = store_tlv(&mut vm, PointerType::NoritoBytes, &norito_blob(&address));
    assert!(matches!(
        CoreHost::decode_contract_instance_lookup(&vm, by_address),
        Ok(ContractInstanceLookup::Address(ref decoded)) if *decoded == address
    ));
    assert_local_refusal_defers(refuse_decode(|| {
        CoreHost::decode_contract_instance_lookup(&vm, by_address)
    }));
    let by_alias = store_tlv(
        &mut vm,
        PointerType::Name,
        &norito_blob(&local_refusal_name()),
    );
    assert_local_refusal_defers(refuse_decode(|| {
        CoreHost::decode_contract_instance_lookup(&vm, by_alias)
    }));
    let malformed_address = store_tlv(&mut vm, PointerType::NoritoBytes, LOCAL_REFUSAL_MALFORMED);
    assert_completed_trap!(
        CoreHost::decode_contract_instance_lookup(&vm, malformed_address),
        VmTrap::NoritoInvalid
    );
    let malformed_alias = store_tlv(&mut vm, PointerType::Name, LOCAL_REFUSAL_MALFORMED);
    assert_completed_trap!(
        CoreHost::decode_contract_instance_lookup(&vm, malformed_alias),
        VmTrap::DecodeError
    );
}

#[test]
fn local_refusal_decode_tlv_json_defers() {
    let json = Json::new(LOCAL_REFUSAL_LABEL);
    let mut vm = IVM::new(u64::MAX);
    let pointer = store_tlv(&mut vm, PointerType::Json, &norito_blob(&json));
    assert_eq!(
        CoreHost::decode_tlv_json(&vm, pointer).expect("complete decode"),
        json
    );
    assert_local_refusal_defers(refuse_decode(|| CoreHost::decode_tlv_json(&vm, pointer)));
    let malformed = store_tlv(&mut vm, PointerType::Json, LOCAL_REFUSAL_MALFORMED);
    assert_completed_trap!(
        CoreHost::decode_tlv_json(&vm, malformed),
        VmTrap::DecodeError
    );
}

#[test]
fn local_refusal_payload_decoders_defer() {
    let name = local_refusal_name();
    let framed = norito_blob(&name);
    assert_eq!(
        CoreHost::decode_name_payload(&framed).expect("complete decode"),
        name
    );
    assert_local_refusal_defers(refuse_decode(|| CoreHost::decode_name_payload(&framed)));
    assert_completed_trap!(
        CoreHost::decode_name_payload(LOCAL_REFUSAL_MALFORMED),
        VmTrap::DecodeError
    );
    assert_eq!(
        CoreHost::decode_header::<Name>(&framed).expect("complete decode"),
        name
    );
    assert_local_refusal_defers(refuse_decode(|| CoreHost::decode_header::<Name>(&framed)));
    assert_completed_trap!(
        CoreHost::decode_header::<Name>(LOCAL_REFUSAL_MALFORMED),
        VmTrap::NoritoInvalid
    );
}

#[test]
fn local_refusal_decode_optional_evidence_hashes_defers() {
    let hashes = vec![Hash::new(LOCAL_REFUSAL_LABEL.as_bytes())];
    let mut vm = IVM::new(u64::MAX);
    let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, &norito_blob(&hashes));
    assert_eq!(
        CoreHost::decode_optional_evidence_hashes(&vm, pointer).expect("complete decode"),
        hashes
    );
    assert_local_refusal_defers(refuse_decode(|| {
        CoreHost::decode_optional_evidence_hashes(&vm, pointer)
    }));
    let malformed = store_tlv(&mut vm, PointerType::NoritoBytes, LOCAL_REFUSAL_MALFORMED);
    assert_completed_trap!(
        CoreHost::decode_optional_evidence_hashes(&vm, malformed),
        VmTrap::DecodeError
    );
}

#[test]
fn local_refusal_decode_durable_state_path_payload_defers() {
    let host = CoreHost::new(fixture_account("alice"));
    let mut vm = IVM::new(u64::MAX);
    let pointer = store_state_path_tlv(&mut vm, &"target/large");
    assert_eq!(
        host.decode_durable_state_path_payload(&vm, pointer)
            .expect("complete decode")
            .0,
        state_path_for_test(&"target/large")
    );
    assert_local_refusal_defers(refuse_decode(|| {
        host.decode_durable_state_path_payload(&vm, pointer)
    }));
    let malformed = store_tlv(&mut vm, PointerType::NoritoBytes, LOCAL_REFUSAL_MALFORMED);
    assert_completed_trap!(
        host.decode_durable_state_path_payload(&vm, malformed),
        VmTrap::DecodeError
    );
}

#[test]
fn local_refusal_soracloud_request_decode_defers() {
    let mut host = CoreHost::new(fixture_account("alice"));
    let mut vm = IVM::new(1_000);
    let request = SoracloudHostRequestEnvelopeV1 {
        schema_version: SORACLOUD_HOST_REQUEST_VERSION_V1,
        operation: SoracloudHostOperationV1::ReadConfig,
        payload: SoracloudHostRequestPayloadV1::ReadConfig(
            iroha_data_model::soracloud::SoracloudReadConfigRequestV1 {
                config_name: LOCAL_REFUSAL_LABEL.to_owned(),
            },
        ),
    };
    let pointer = store_tlv(
        &mut vm,
        PointerType::SoracloudRequest,
        &norito_blob(&request),
    );
    vm.set_register(10, pointer);
    assert_local_refusal_defers(refuse_decode(|| {
        host.syscall(ivm_sys::SYSCALL_SORACLOUD_READ_CONFIG, &mut vm)
    }));
    let malformed = store_tlv(
        &mut vm,
        PointerType::SoracloudRequest,
        LOCAL_REFUSAL_MALFORMED,
    );
    vm.set_register(10, malformed);
    assert_completed_trap!(
        host.syscall(ivm_sys::SYSCALL_SORACLOUD_READ_CONFIG, &mut vm),
        VmTrap::DecodeError
    );
    assert!(host.queued.is_empty());
}

#[test]
fn local_refusal_decode_opaque_instruction_defers() {
    let host = CoreHost::new(fixture_account("alice"));
    let mut vm = IVM::new(u64::MAX);
    let instruction = InstructionBox::from(RegisterBox::from(Register::domain(Domain::new(
        local_refusal_domain(),
    ))));
    let pointer = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &norito_blob(&instruction),
    );
    vm.set_register(10, pointer);
    assert_local_refusal_defers(refuse_decode(|| host.decode_opaque_instruction(&vm)));
    let malformed = store_tlv(&mut vm, PointerType::NoritoBytes, LOCAL_REFUSAL_MALFORMED);
    vm.set_register(10, malformed);
    assert_completed_trap!(host.decode_opaque_instruction(&vm), VmTrap::NoritoInvalid);
}

#[test]
fn local_refusal_fastpq_batch_decode_defers_without_queueing() {
    let mut host = CoreHost::new(fixture_account("alice"));
    let mut vm = IVM::new(u64::MAX);
    let asset_def: AssetDefinitionId =
        iroha_data_model::asset::AssetDefinitionId::derive_from_components(
            local_refusal_domain(),
            "xor".parse().unwrap(),
        );
    let batch = TransferAssetBatch::new(vec![TransferAssetBatchEntry::new(
        fixture_account("alice"),
        fixture_account("bob"),
        asset_def,
        1_u64,
    )]);
    let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, &norito_blob(&batch));
    vm.set_register(10, pointer);
    assert_local_refusal_defers(refuse_decode(|| host.apply_fastpq_batch_from_tlv(&mut vm)));
    assert!(host.queued.is_empty());
    let malformed = store_tlv(&mut vm, PointerType::NoritoBytes, LOCAL_REFUSAL_MALFORMED);
    vm.set_register(10, malformed);
    assert_completed_trap!(
        host.apply_fastpq_batch_from_tlv(&mut vm),
        VmTrap::DecodeError
    );
    assert!(host.queued.is_empty());
}

#[test]
fn local_refusal_core_query_projection_decode_defers() {
    let mut host = CoreHost::new(fixture_account("alice"));
    let mut vm = IVM::new(u64::MAX);
    let view = CoreHost::project_domain(
        Domain::new(local_refusal_domain()).build(&fixture_account("alice")),
    );
    let option = CoreHost::encode_norito_payload(&Some(view.clone())).expect("encode option");
    let page = CoreHost::encode_norito_payload(
        &QueryPageV1::from_window(0, vec![view], false).expect("one-item page"),
    )
    .expect("encode page");
    let gas_ctx = QueryGasContext::singular();
    assert_local_refusal_defers(refuse_decode(|| {
        host.finish_and_materialize_core_query_option::<DomainView>(
            &mut vm,
            u64::MAX,
            &gas_ctx,
            (1, 0),
            (&option, CoreHost::DOMAIN_VIEW_WORDS),
            |value| CoreHost::prepare_domain_view(&value),
        )
    }));
    assert_local_refusal_defers(refuse_decode(|| {
        host.finish_and_materialize_core_query_page::<DomainView>(
            &mut vm,
            u64::MAX,
            &gas_ctx,
            (1, 0),
            (&page, CoreHost::DOMAIN_VIEW_WORDS),
            |value| CoreHost::prepare_domain_view(&value),
        )
    }));
    assert_completed_trap!(
        host.finish_and_materialize_core_query_option::<DomainView>(
            &mut vm,
            u64::MAX,
            &gas_ctx,
            (1, 0),
            (LOCAL_REFUSAL_MALFORMED, CoreHost::DOMAIN_VIEW_WORDS),
            |value| CoreHost::prepare_domain_view(&value),
        ),
        VmTrap::DecodeError
    );
    assert_completed_trap!(
        host.finish_and_materialize_core_query_page::<DomainView>(
            &mut vm,
            u64::MAX,
            &gas_ctx,
            (1, 0),
            (LOCAL_REFUSAL_MALFORMED, CoreHost::DOMAIN_VIEW_WORDS),
            |value| CoreHost::prepare_domain_view(&value),
        ),
        VmTrap::DecodeError
    );
}

#[test]
fn local_refusal_register_contract_code_syscall_defers_without_queueing() {
    let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
    let key_pair = KeyPair::random();
    let mut host = local_contract_host(AccountId::of(key_pair.public_key().clone()));
    let code_hash = Hash::new(b"local-refusal-contract-code");
    let request = scode::RegisterSmartContractCode {
        artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
            DataSpaceId::UNIVERSAL,
            code_hash,
        ),
        manifest: iroha_data_model::smart_contract::manifest::ContractManifest {
            events: Vec::new(),
            enum_types: Vec::new(),
            permissions: Vec::new(),
            seiyaku_name: None,
            code_hash: Some(code_hash),
            abi_hash: Some(Hash::new(b"local-refusal-contract-abi")),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_messages: None,
            error_types: None,
            provenance: None,
        }
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &key_pair,
        )
        .expect("sign bounded fixture manifest"),
    };
    let mut vm = IVM::new(1_000);
    let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, &norito_blob(&request));
    vm.set_register(10, pointer);
    assert_local_refusal_defers(refuse_decode(|| {
        host.syscall(ivm_sys::SYSCALL_REGISTER_SMART_CONTRACT_CODE, &mut vm)
    }));
    assert!(host.queued.is_empty());
    let malformed = store_tlv(&mut vm, PointerType::NoritoBytes, LOCAL_REFUSAL_MALFORMED);
    vm.set_register(10, malformed);
    assert_completed_trap!(
        host.syscall(ivm_sys::SYSCALL_REGISTER_SMART_CONTRACT_CODE, &mut vm),
        VmTrap::DecodeError
    );
    assert!(host.queued.is_empty());
}

#[test]
fn local_refusal_zk_read_requests_defer_without_publishing_a_response() {
    let roots = norito_blob(&ivm::zk_verify::RootsGetRequest {
        asset_id: LOCAL_REFUSAL_LABEL.to_owned(),
        max: 1,
    });
    let tally = norito_blob(&ivm::zk_verify::VoteGetTallyRequest {
        election_id: LOCAL_REFUSAL_LABEL.to_owned(),
    });
    for (syscall, payload) in [
        (ivm_sys::SYSCALL_ZK_ROOTS_GET, roots),
        (ivm_sys::SYSCALL_ZK_VOTE_GET_TALLY, tally),
    ] {
        let mut host = CoreHost::new(fixture_account("alice"));
        let mut vm = IVM::new(10_000);
        let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
        vm.set_register(10, pointer);
        assert_local_refusal_defers(refuse_decode(|| host.syscall(syscall, &mut vm)));
        assert_eq!(vm.register(10), pointer);
        let malformed = store_tlv(&mut vm, PointerType::NoritoBytes, LOCAL_REFUSAL_MALFORMED);
        vm.set_register(10, malformed);
        assert_completed_trap!(host.syscall(syscall, &mut vm), VmTrap::NoritoInvalid);
        assert_eq!(vm.register(10), malformed);
    }
}

#[test]
fn local_refusal_json_tlv_syscall_arms_defer_without_queueing() {
    for syscall in [
        ivm_sys::SYSCALL_UNREGISTER_PEER,
        ivm_sys::SYSCALL_CREATE_TRIGGER,
    ] {
        let mut host = CoreHost::new(fixture_account("alice"));
        let mut vm = IVM::new(u64::MAX);
        let pointer = store_tlv(
            &mut vm,
            PointerType::Json,
            &norito_blob(&Json::new(LOCAL_REFUSAL_LABEL)),
        );
        vm.set_register(10, pointer);
        assert_local_refusal_defers(refuse_decode(|| host.syscall(syscall, &mut vm)));
        assert!(host.queued.is_empty());
        let malformed = store_tlv(&mut vm, PointerType::Json, LOCAL_REFUSAL_MALFORMED);
        vm.set_register(10, malformed);
        assert_completed_trap!(host.syscall(syscall, &mut vm), VmTrap::DecodeError);
        assert!(host.queued.is_empty());
    }
}

#[test]
fn local_refusal_permission_readings_defer_instead_of_falling_back() {
    let permission = Permission::new(LOCAL_REFUSAL_LABEL.to_owned(), Json::new(()));
    let value = local_refusal_json_value(&permission);
    assert_eq!(
        CoreHost::permission_from_value(&value).expect("complete reading"),
        permission
    );
    assert_local_refusal_defers(refuse_decode(|| CoreHost::permission_from_value(&value)));
    assert_completed_trap!(
        CoreHost::permission_from_value(&local_refusal_json_value(&5_u32)),
        VmTrap::DecodeError
    );
    let json = Json::new(permission.clone());
    assert_eq!(
        CoreHost::permission_from_json(&json).expect("complete reading"),
        permission
    );
    assert_local_refusal_defers(refuse_decode(|| CoreHost::permission_from_json(&json)));

    let permissions = Permissions::from_iter([permission.clone()]);
    let list = local_refusal_json_value(&permissions);
    assert_eq!(
        CoreHost::permissions_from_value(&list).expect("complete reading"),
        permissions
    );
    assert_local_refusal_defers(refuse_decode(|| CoreHost::permissions_from_value(&list)));
    let json = Json::new(permissions.clone());
    assert_local_refusal_defers(refuse_decode(|| CoreHost::permissions_from_json(&json)));
}

#[test]
fn local_refusal_key_and_peer_readings_defer_instead_of_falling_back() {
    let public_key = ALICE_KEYPAIR.public_key().clone();
    let json = Json::new(public_key.clone());
    assert_eq!(
        CoreHost::public_key_from_json(&json).expect("complete reading"),
        public_key
    );
    assert_local_refusal_defers(refuse_decode(|| CoreHost::public_key_from_json(&json)));
    assert_completed_trap!(
        CoreHost::public_key_from_json(&Json::new(5_u32)),
        VmTrap::DecodeError
    );

    let request = RegisterPeerWithPop::new(PeerId::new(public_key), vec![1, 2, 3, 4]);
    let json = Json::new(request.clone());
    assert_eq!(
        CoreHost::register_peer_from_json(&json).expect("complete reading"),
        request
    );
    assert_local_refusal_defers(refuse_decode(|| CoreHost::register_peer_from_json(&json)));
    let value = local_refusal_json_value(&request);
    assert_eq!(
        CoreHost::register_peer_from_value(&value).expect("complete reading"),
        request
    );
    assert_local_refusal_defers(refuse_decode(|| CoreHost::register_peer_from_value(&value)));
    assert_completed_trap!(
        CoreHost::register_peer_from_value(&local_refusal_json_value(&5_u32)),
        VmTrap::DecodeError
    );
}

#[test]
fn local_refusal_trigger_readings_defer_instead_of_falling_back() {
    let trigger_id: TriggerId = LOCAL_REFUSAL_LABEL.parse().expect("fixture trigger id");
    let filter = EventFilterBox::from(
        iroha_data_model::events::execute_trigger::ExecuteTriggerEventFilter::new()
            .for_trigger(trigger_id),
    );
    let filter_value = local_refusal_json_value(&filter);
    assert!(CoreHost::decode_trigger_filter(filter_value.clone()).is_ok());
    assert_local_refusal_defers(refuse_decode(|| {
        CoreHost::decode_trigger_filter(filter_value.clone())
    }));
    assert_completed_trap!(
        CoreHost::decode_trigger_filter(local_refusal_json_value(&5_u32)),
        VmTrap::DecodeError
    );

    let action = iroha_data_model::trigger::action::Action::new(
        Executable::Ivm(IvmBytecode::from_compiled(
            ivm::ProgramMetadata::default().encode(),
        )),
        Repeats::Exactly(1),
        fixture_account("alice"),
        filter,
    )
    .expect("trigger action fixture satisfies validation invariants");
    let action_value = local_refusal_json_value(&action);
    assert!(CoreHost::decode_trigger_action_spec(action_value.clone()).is_ok());
    assert_local_refusal_defers(refuse_decode(|| {
        CoreHost::decode_trigger_action_spec(action_value.clone())
    }));
    assert_completed_trap!(
        CoreHost::decode_trigger_action_spec(local_refusal_json_value(&5_u32)),
        VmTrap::DecodeError
    );

    let mut fields = BTreeMap::new();
    fields.insert(
        "label".to_owned(),
        local_refusal_json_value(&LOCAL_REFUSAL_LABEL),
    );
    assert_local_refusal_defers(refuse_decode(|| {
        CoreHost::take_json_field::<String>(&mut fields.clone(), "label")
    }));
    assert_eq!(
        CoreHost::take_json_field::<String>(&mut fields.clone(), "label")
            .expect("complete reading"),
        LOCAL_REFUSAL_LABEL
    );
    assert_completed_trap!(
        CoreHost::take_json_field::<u32>(&mut fields, "label"),
        VmTrap::DecodeError
    );
}

#[test]
fn subscription_json_distinguishes_document_limit_from_local_refusal() {
    use iroha_primitives::json::MAX_JSON_BYTES;
    let policy = ivm::SyscallPolicy::AbiV1Oracle;
    // Both quotes count towards the canonical UTF-8 document limit.
    let at_limit = "x".repeat(MAX_JSON_BYTES - 2);
    let original = Json::new(at_limit.clone());
    assert_eq!(original.get().len(), MAX_JSON_BYTES);
    for selected in [
        policy,
        ivm::SyscallPolicy::AbiV1,
        ivm::SyscallPolicy::AbiV1RuntimeLifecycle,
    ] {
        assert_eq!(
            CoreHost::subscription_json(selected, at_limit.clone()).unwrap(),
            original
        );
    }
    assert_completed_trap!(
        CoreHost::subscription_json(ivm::SyscallPolicy::AbiV1GenericCarrier, at_limit),
        VmTrap::PermissionDenied
    );
    assert_completed_trap!(
        CoreHost::subscription_json(policy, "x".repeat(MAX_JSON_BYTES - 1)),
        VmTrap::NoritoInvalid
    );
    let delta = SubscriptionUsageDelta {
        subscription_nft_id: "sub-usage$subscriptions.universal".parse().unwrap(),
        unit_key: local_refusal_name(),
        delta: Quantity::from(1_u32),
    };
    let expected = Json::new(delta.clone());
    assert_local_refusal_defers(refuse_decode(|| {
        CoreHost::subscription_json(policy, delta.clone())
    }));
    assert_eq!(
        CoreHost::subscription_json(policy, delta).unwrap(),
        expected
    );
}

#[test]
fn subscription_json_failure_discards_only_the_staged_queue() {
    use iroha_primitives::json::MAX_JSON_BYTES;
    let mut host = CoreHost::new(fixture_account("alice"));
    let vm = oracle_gas_tests::probe(None);
    let policy = vm.syscall_policy();
    assert_eq!(policy, ivm::SyscallPolicy::AbiV1Oracle);
    let trigger = |name: &str| {
        InstructionBox::from(UnregisterBox::from(Unregister::trigger(
            name.parse().unwrap(),
        )))
    };
    let prior = trigger("prior");
    host.queue_instruction(prior.clone()).unwrap();
    for local in [false, true] {
        let outcome = host.stage_queued_syscall(&vm, |staging| {
            let gas = staging.queue_instruction(trigger("staged"))?;
            if local {
                refuse_decode(|| {
                    CoreHost::subscription_json(policy, LOCAL_REFUSAL_LABEL.to_owned())
                })?;
            } else {
                CoreHost::subscription_json(policy, "x".repeat(MAX_JSON_BYTES - 1))?;
            }
            Ok(gas)
        });
        if local {
            assert_local_refusal_defers(outcome);
        } else {
            assert_completed_trap!(outcome, VmTrap::NoritoInvalid);
        }
        assert_eq!(host.queued, vec![prior.clone()]);
    }
}

#[test]
fn local_refusal_subscription_usage_arguments_defer() {
    let mut host = CoreHost::new(fixture_account("alice"));
    host.args = Some(Json::new(SubscriptionUsageDelta {
        subscription_nft_id: "sub-usage$subscriptions.universal".parse().unwrap(),
        unit_key: local_refusal_name(),
        delta: Quantity::from(1_u32),
    }));
    assert_local_refusal_defers(refuse_decode(|| {
        host.subscription_record_usage(ivm::SyscallPolicy::AbiV1)
    }));
    assert!(host.queued.is_empty());
    host.args = Some(Json::new(5_u32));
    assert_completed_trap!(
        host.subscription_record_usage(ivm::SyscallPolicy::AbiV1),
        VmTrap::NoritoInvalid
    );
    assert!(host.queued.is_empty());
}

#[test]
fn local_refusal_subscription_metadata_readings_defer() {
    let provider = fixture_account_in_domain("acme", "commerce");
    let subscriber = fixture_account_in_domain("alice", "users");
    let plan_id: AssetDefinitionId =
        iroha_data_model::asset::AssetDefinitionId::derive_from_components(
            DomainId::try_new("commerce", "universal").unwrap(),
            "usage_plan".parse().unwrap(),
        );
    let malformed_plan_id: AssetDefinitionId =
        iroha_data_model::asset::AssetDefinitionId::derive_from_components(
            DomainId::try_new("commerce", "universal").unwrap(),
            "malformed_plan".parse().unwrap(),
        );
    let plan = SubscriptionPlan {
        provider: provider.clone(),
        billing: SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                period_ms: 1_000,
            }),
            bill_for: SubscriptionBillFor::PreviousPeriod,
            retry_backoff_ms: 100,
            max_failures: 3,
            grace_ms: 500,
        },
        pricing: SubscriptionPricing::Usage(SubscriptionUsagePricing {
            unit_price: Quantity::from(2_u32),
            unit_key: local_refusal_name(),
            asset_definition: plan_id.clone(),
        }),
    };
    let plan_key: Name = SUBSCRIPTION_PLAN_METADATA_KEY.parse().unwrap();
    let mut plan_def = AssetDefinition::new(
        plan_id.clone(),
        "usage_plan".to_owned(),
        NumericSpec::integer(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    )
    .build(&provider);
    plan_def
        .metadata
        .insert(plan_key.clone(), Json::new(plan.clone()));
    let mut malformed_plan_def = AssetDefinition::new(
        malformed_plan_id.clone(),
        "malformed_plan".to_owned(),
        NumericSpec::integer(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    )
    .build(&provider);
    malformed_plan_def
        .metadata
        .insert(plan_key, Json::new(5_u32));
    let state_key: Name = SUBSCRIPTION_METADATA_KEY.parse().unwrap();
    let subscription_state = SubscriptionState {
        plan_id: plan_id.clone(),
        provider: provider.clone(),
        subscriber: subscriber.clone(),
        status: SubscriptionStatus::Active,
        current_period_start_ms: 0,
        current_period_end_ms: 1_000,
        next_charge_ms: 1_000,
        cancel_at_period_end: false,
        cancel_at_ms: None,
        failure_count: 0,
        usage_accumulated: BTreeMap::new(),
        billing_trigger_id: "sub-usage".parse().unwrap(),
    };
    let nft_id: NftId = "sub-usage$subscriptions.universal".parse().unwrap();
    let malformed_nft_id: NftId = "sub-malformed$subscriptions.universal".parse().unwrap();
    let mut nft_meta = Metadata::default();
    nft_meta.insert(state_key.clone(), Json::new(subscription_state.clone()));
    let mut malformed_meta = Metadata::default();
    malformed_meta.insert(state_key, Json::new(5_u32));
    let world = World::with_assets(
        vec![
            Domain::new(DomainId::try_new("commerce", "universal").unwrap()).build(&provider),
            Domain::new(DomainId::try_new("users", "universal").unwrap()).build(&provider),
            Domain::new(DomainId::try_new("subscriptions", "universal").unwrap()).build(&provider),
        ],
        vec![
            build_fixture_account(&provider, &provider),
            build_fixture_account(&subscriber, &provider),
        ],
        [plan_def, malformed_plan_def],
        [],
        [
            Nft::new(nft_id.clone(), nft_meta).build(&subscriber),
            Nft::new(malformed_nft_id.clone(), malformed_meta).build(&subscriber),
        ],
    );
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let view = state.view();

    assert_eq!(
        CoreHost::subscription_plan(&view, &plan_id).expect("complete reading"),
        plan
    );
    assert_local_refusal_defers(refuse_decode(|| {
        CoreHost::subscription_plan(&view, &plan_id)
    }));
    assert_completed_trap!(
        CoreHost::subscription_plan(&view, &malformed_plan_id),
        VmTrap::NoritoInvalid
    );
    assert_eq!(
        CoreHost::subscription_state_and_owner(&view, &nft_id)
            .expect("complete reading")
            .0,
        subscription_state
    );
    assert_local_refusal_defers(refuse_decode(|| {
        CoreHost::subscription_state_and_owner(&view, &nft_id)
    }));
    assert_completed_trap!(
        CoreHost::subscription_state_and_owner(&view, &malformed_nft_id),
        VmTrap::NoritoInvalid
    );
}

#[test]
fn local_refusal_axt_proof_envelope_defers_without_a_reject_record() {
    let dsid = DataSpaceId::new(105);
    let manifest_root = [0xA5; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, 5);
    let mut host = CoreHost::new(fixture_account("alice"))
        .with_axt_policy_snapshot(&snapshot)
        .expect("canonical policy snapshot");
    let policy = host.policy_entry_for(dsid).expect("policy entry");
    let proof = proof_blob_for(dsid, manifest_root, b"local-refusal-proof", 20);
    assert_local_refusal_defers(refuse_decode(|| {
        host.validate_axt_proof(dsid, &proof, policy)
    }));
    assert!(
        host.take_axt_reject_for_tests().is_none(),
        "a local refusal is not a verdict on the proof"
    );
    let malformed = ProofBlob {
        payload: LOCAL_REFUSAL_MALFORMED.to_vec(),
        expiry_slot: Some(20),
    };
    assert_completed_trap!(
        host.validate_axt_proof(dsid, &malformed, policy),
        VmTrap::NoritoInvalid
    );
    let reject = host.take_axt_reject_for_tests().expect("reject context");
    assert_eq!(reject.reason, AxtRejectReason::Proof);
}

#[test]
fn local_refusal_axt_verify_ds_proof_defers_without_a_reject_record() {
    let dsid = DataSpaceId::new(106);
    let manifest_root = [0xA6; 32];
    let descriptor = axt::AxtDescriptor {
        dsids: vec![dsid],
        touches: Vec::new(),
    };
    let snapshot = make_policy_snapshot(dsid, manifest_root, 5);
    let mut host = CoreHost::new(fixture_account("alice"))
        .with_axt_policy_snapshot(&snapshot)
        .expect("canonical policy snapshot");
    let mut vm = IVM::new(10_000);
    begin_axt_envelope(&mut host, &mut vm, &descriptor);
    let proof = proof_blob_for(dsid, manifest_root, b"local-refusal-ds-proof", 20);
    let ds_pointer = store_tlv(&mut vm, PointerType::DataSpaceId, &norito_blob(&dsid));
    let proof_pointer = store_tlv(&mut vm, PointerType::ProofBlob, &norito_blob(&proof));
    vm.set_register(10, ds_pointer);
    vm.set_register(11, proof_pointer);
    assert_local_refusal_defers(refuse_decode(|| {
        host.syscall(ivm_sys::SYSCALL_VERIFY_DS_PROOF, &mut vm)
    }));
    assert!(
        host.take_axt_reject_for_tests().is_none(),
        "a local refusal is not a verdict on the proof"
    );
    let malformed = store_tlv(&mut vm, PointerType::ProofBlob, LOCAL_REFUSAL_MALFORMED);
    vm.set_register(10, ds_pointer);
    vm.set_register(11, malformed);
    assert_completed_trap!(
        host.syscall(ivm_sys::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        VmTrap::NoritoInvalid
    );
    let reject = host.take_axt_reject_for_tests().expect("reject context");
    assert_eq!(reject.reason, AxtRejectReason::Proof);
}

#[test]
fn local_refusal_stark_open_proof_defers_instead_of_a_decode_status() {
    let host = CoreHost::new(fixture_account("alice"));
    let open = iroha_data_model::zk::StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![[7; 32]]],
        envelope_bytes: LOCAL_REFUSAL_LABEL.as_bytes().to_vec(),
    };
    let mut envelope = iroha_data_model::zk::OpenVerifyEnvelope {
        backend: BackendTag::Stark,
        circuit_id: iroha_data_model::zk::ZK_BACKEND_STARK_FRI_V1.to_owned(),
        vk_hash: [1; 32],
        public_inputs: vec![1],
        proof_bytes: norito_blob(&open),
        aux: Vec::new(),
    };
    let record = VerifyingKeyRecord::new(
        1,
        &envelope.circuit_id,
        BackendTag::Stark,
        "goldilocks",
        [1; 32],
        [2; 32],
    );
    let backend = iroha_data_model::zk::ZK_BACKEND_STARK_FRI_V1;
    assert!(matches!(
        host.validate_proof_len(&record, backend, &envelope),
        Ok(())
    ));
    assert!(matches!(
        refuse_decode(|| host.validate_proof_len(&record, backend, &envelope)),
        Err(crate::zk::VerificationAttemptError::Deferred(_))
    ));
    envelope.proof_bytes = LOCAL_REFUSAL_MALFORMED.to_vec();
    for refused in [false, true] {
        let result = if refused {
            refuse_decode(|| host.validate_proof_len(&record, backend, &envelope))
        } else {
            host.validate_proof_len(&record, backend, &envelope)
        };
        assert!(matches!(
            result,
            Err(crate::zk::VerificationAttemptError::Rejected(
                ivm::host::ERR_DECODE
            ))
        ));
    }
}

// The regression the B8 audit found: a frame that breaks the limits it sets itself is the same
// verdict on every node. CREATE_TRIGGER whose object-form `executable` carries such an instruction
// traps outside any scope, under an observer and inside an unrelated live scope. A JSON rule that
// deferred every JSON limit made every node retry the block that carries it, forever.
#[test]
fn local_refusal_create_trigger_with_a_self_limited_instruction_traps_on_every_node() {
    use iroha_data_model::prelude::{InstructionBox, Level, Log};
    let (forged, _) = crate::execution_attempt::forged_instruction::self_limited_instruction_json();
    let instruction = InstructionBox::from(Log::new(Level::INFO, "a".repeat(48)));
    let valid = norito::json::to_json(&instruction).expect("instruction literal");
    let authority = fixture_account("alice");
    let trigger_id: TriggerId = LOCAL_REFUSAL_LABEL.parse().expect("fixture trigger id");
    let filter = EventFilterBox::from(
        iroha_data_model::events::execute_trigger::ExecuteTriggerEventFilter::new()
            .for_trigger(trigger_id.clone()),
    );
    let mut action = BTreeMap::new();
    action.insert(
        "executable".to_owned(),
        local_refusal_json_value(&Executable::from([instruction])),
    );
    action.insert(
        "repeats".to_owned(),
        local_refusal_json_value(&Repeats::Exactly(1)),
    );
    action.insert("authority".to_owned(), local_refusal_json_value(&authority));
    action.insert("filter".to_owned(), local_refusal_json_value(&filter));
    let mut spec = BTreeMap::new();
    spec.insert("id".to_owned(), json::Value::String(trigger_id.to_string()));
    spec.insert("action".to_owned(), json::Value::Object(action));
    let text = norito::json::to_json(&json::Value::Object(spec)).expect("spec text");
    assert_eq!(text.matches(valid.as_str()).count(), 1);
    let parse = |text: &str| -> json::Value { norito::json::from_str(text).expect("spec JSON") };
    let valid_spec = parse(&text);
    let forged_spec = parse(&text.replace(valid.as_str(), &forged));
    let create = |host: &mut CoreHost, spec: &json::Value| {
        let mut vm = IVM::new(u64::MAX);
        let pointer = store_tlv(&mut vm, PointerType::Json, &norito_blob(&Json::from(spec)));
        vm.set_register(10, pointer);
        host.syscall(ivm_sys::SYSCALL_CREATE_TRIGGER, &mut vm)
    };
    let mut host = CoreHost::new(authority.clone());
    assert!(create(&mut host, &valid_spec).is_ok());
    assert_eq!(host.queued.len(), 1);

    let mut host = CoreHost::new(authority);
    assert_completed_trap!(create(&mut host, &forged_spec), VmTrap::DecodeError);
    let observed = norito::core::classify_decode_attempt(|| {
        Ok::<_, norito::Error>(create(&mut host, &forged_spec))
    })
    .expect("the observer returns the syscall's own result");
    assert_completed_trap!(observed, VmTrap::DecodeError);
    let unrelated =
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64);
    assert_completed_trap!(
        norito::core::with_decode_limits_scope(unrelated, || create(&mut host, &forged_spec)),
        VmTrap::DecodeError
    );
    assert!(host.queued.is_empty());
}

// A nested short frame has the same length mismatch and trap at either configured ceiling.
// Only the isolated child changes the process-wide setting.
#[test]
fn local_refusal_create_trigger_under_two_archive_ceilings_traps_alike() {
    const EXACT: &str = "smartcontracts::ivm::host::tests::local_refusal_create_trigger_under_two_archive_ceilings_traps_alike";
    if crate::unit_test_support::run_in_isolated_harness(EXACT) {
        return;
    }
    use base64::Engine as _;
    use iroha_data_model::prelude::{InstructionBox, Level, Log};
    // The default configured cap, and a node that configured twice as much.
    const NARROW: u64 = 64 << 20;
    const WIDE: u64 = 128 << 20;
    let instruction = InstructionBox::from(Log::new(Level::INFO, "a".repeat(48)));
    let valid = norito::json::to_json(&instruction).expect("instruction literal");
    let mut frame = norito::encode_canonical(&instruction).expect("canonical instruction frame");
    frame[23..31].copy_from_slice(&(NARROW + 1).to_le_bytes());
    let short = format!(
        "\"{}\"",
        base64::engine::general_purpose::STANDARD.encode(&frame)
    );
    let authority = fixture_account("alice");
    let trigger_id: TriggerId = LOCAL_REFUSAL_LABEL.parse().expect("fixture trigger id");
    let filter = EventFilterBox::from(
        iroha_data_model::events::execute_trigger::ExecuteTriggerEventFilter::new()
            .for_trigger(trigger_id.clone()),
    );
    let mut action = BTreeMap::new();
    action.insert(
        "executable".to_owned(),
        local_refusal_json_value(&Executable::from([instruction])),
    );
    action.insert(
        "repeats".to_owned(),
        local_refusal_json_value(&Repeats::Exactly(1)),
    );
    action.insert("authority".to_owned(), local_refusal_json_value(&authority));
    action.insert("filter".to_owned(), local_refusal_json_value(&filter));
    let mut spec = BTreeMap::new();
    spec.insert("id".to_owned(), json::Value::String(trigger_id.to_string()));
    spec.insert("action".to_owned(), json::Value::Object(action));
    let text = norito::json::to_json(&json::Value::Object(spec)).expect("spec text");
    assert_eq!(text.matches(valid.as_str()).count(), 1);
    let spec: json::Value =
        norito::json::from_str(&text.replace(valid.as_str(), &short)).expect("spec JSON");
    let at = |cap: u64| {
        norito::core::set_max_archive_len(cap);
        let error = norito::json::from_str::<InstructionBox>(&short).unwrap_err();
        let mut host = CoreHost::new(authority.clone());
        let mut vm = IVM::new(u64::MAX);
        let pointer = store_tlv(&mut vm, PointerType::Json, &norito_blob(&Json::from(&spec)));
        vm.set_register(10, pointer);
        let result = host.syscall(ivm_sys::SYSCALL_CREATE_TRIGGER, &mut vm);
        (error, result, host.queued.len())
    };
    let before = norito::core::max_archive_len();
    let narrow = at(NARROW);
    let wide = at(WIDE);
    norito::core::set_max_archive_len(before);
    for error in [&narrow.0, &wide.0] {
        assert!(
            matches!(error, norito::json::Error::Message(text) if text == "length mismatch"),
            "{error:?}"
        );
    }
    assert_eq!(format!("{:?}", narrow.1), format!("{:?}", wide.1));
    assert_eq!((narrow.2, wide.2), (0, 0));
    assert_completed_trap!(narrow.1, VmTrap::DecodeError);
    assert_completed_trap!(wide.1, VmTrap::DecodeError);
}

// A refusal inside the data model's base64 decode of an Action, the trigger's first reading, is
// local: at every enclosing allocation ceiling the reading completes or defers. It never falls
// through to the object reading, which traps for a string.
#[test]
fn local_refusal_inside_a_base64_action_defers_at_every_ceiling() {
    let trigger_id: TriggerId = LOCAL_REFUSAL_LABEL.parse().expect("fixture trigger id");
    let action = iroha_data_model::trigger::action::Action::new(
        Executable::Ivm(IvmBytecode::from_compiled(
            ivm::ProgramMetadata::default().encode(),
        )),
        Repeats::Exactly(1),
        fixture_account("alice"),
        iroha_data_model::events::execute_trigger::ExecuteTriggerEventFilter::new()
            .for_trigger(trigger_id),
    )
    .expect("trigger action fixture satisfies validation invariants");
    let value = local_refusal_json_value(&action);
    let mut deferred = 0_usize;
    let mut ceiling = 0_usize;
    loop {
        let limits = norito::core::DecodeLimits::new(
            usize::MAX,
            usize::MAX,
            usize::MAX,
            ceiling,
            usize::MAX,
        );
        match norito::core::with_decode_limits_scope(limits, || {
            CoreHost::decode_trigger_action_spec(value.clone())
        }) {
            Ok(decoded) => {
                assert_eq!(decoded, action);
                break;
            }
            Err(error) => {
                assert_local_refusal_defers(Err::<(), _>(error));
                deferred += 1;
            }
        }
        ceiling += if ceiling < 4096 { 1 } else { ceiling / 256 };
        assert!(ceiling < 1 << 24, "the fixture never completed");
    }
    assert!(deferred > 0);
}

#[test]
fn local_refusal_json_budget_of_the_input_traps() {
    use super::decode_refusal::{json_failure, json_reading};
    // A budget that a decode derives from its own input and retires before it returns, such as
    // the payload-derived scope of the nested `norito::decode_canonical` behind an instruction's
    // base64 JSON form, is a limit of the bytes. Every node reaches its refusal, so classified
    // after that budget retires it is a verdict, never a deferral that every node would repeat.
    let value = local_refusal_json_value(&LOCAL_REFUSAL_LABEL.to_owned());
    let refused = || {
        refuse_decode(|| json::from_value::<String>(value.clone()))
            .expect_err("the zero-allocation budget refuses the string copy")
    };
    assert!(matches!(refused(), json::Error::DecodeResource(_)));
    assert_completed_trap!(
        Err::<(), _>(json_failure(VmTrap::DecodeError)(refused())),
        VmTrap::DecodeError
    );
    assert!(matches!(json_reading::<String>(Err(refused())), Ok(None)));
    // While a budget with the refused limit still encloses the caller, the refusal is local.
    assert_local_refusal_defers(refuse_decode(|| {
        Err::<(), _>(json_failure(VmTrap::DecodeError)(refused()))
    }));
}

#[test]
fn local_refusal_public_input_registry_defers_instead_of_an_empty_registry() {
    let name: Name = "pub_key".parse().expect("fixture name");
    let payload = b"hello".to_vec();
    let tlv = make_tlv(PointerType::Blob as u16, &payload);
    let entry = norito::json::object([
        ("name", norito::json::Value::from(name.as_ref())),
        (
            "type_id",
            norito::json::Value::from(u64::from(PointerType::Blob as u16)),
        ),
        ("tlv_hex", norito::json::Value::from(hex::encode(&tlv))),
    ])
    .expect("registry entry");
    let parameters = |registry: norito::json::Value| {
        let mut params = Parameters::default();
        params.set_parameter(Parameter::Custom(CustomParameter::new(
            ivm_metadata::public_inputs_id(),
            Json::from(registry),
        )));
        params
    };
    let committed = parameters(norito::json::Value::Array(vec![entry]));
    let get_public_input = |host: &mut CoreHost| {
        let mut vm = IVM::new(10_000);
        let name_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&name));
        vm.set_register(10, name_ptr);
        host.prepare_syscall(ivm_sys::SYSCALL_GET_PUBLIC_INPUT, vm.syscall_quote())
            .expect("quote public input");
        let result = host.syscall(ivm_sys::SYSCALL_GET_PUBLIC_INPUT, &mut vm);
        let published = (vm.register(10) != name_ptr).then(|| {
            vm.memory
                .validate_tlv(vm.register(10))
                .expect("output tlv")
                .payload
                .to_vec()
        });
        (result, published)
    };

    let mut host = CoreHost::new(fixture_account("alice"));
    refuse_decode(|| host.set_public_inputs_from_parameters(&committed));
    let (refused, published) = get_public_input(&mut host);
    assert_local_refusal_defers(refused);
    assert_eq!(published, None, "a refused registry must not answer");

    host.set_public_inputs_from_parameters(&committed);
    let (answered, published) = get_public_input(&mut host);
    answered.expect("the registry answers once it is read");
    assert_eq!(published, Some(payload));

    // A registry that is not a descriptor list is the same empty registry on every node.
    host.set_public_inputs_from_parameters(&parameters(norito::json::Value::from(5_u64)));
    let (missing, _) = get_public_input(&mut host);
    assert_completed_trap!(missing, VmTrap::PermissionDenied);
}
