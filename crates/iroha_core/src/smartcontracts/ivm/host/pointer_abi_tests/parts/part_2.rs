#[test]
fn register_contract_bytes_syscall_accepts_heap_tlv() {
    let (mut host, mut vm) = local_contract_host_vm(1_000);

    let code_hash = IrohaHash::new(b"heap-bytecode");
    let request = scode::RegisterSmartContractBytes {
        code_hash,
        code: vec![0xAA, 0xBB, 0xCC],
    };
    let payload = norito::to_bytes(&request).expect("encode request");
    let tlv = make_tlv(PointerType::NoritoBytes as u16, &payload);
    let ptr = vm
        .alloc_heap(tlv.len() as u64)
        .expect("allocate heap pointer");
    vm.store_bytes(ptr, &tlv).expect("store heap tlv");
    let heap_bytes = vm
        .memory
        .load_region(ptr, tlv.len() as u64)
        .expect("read heap tlv bytes");
    let tlv_view = pointer_abi::validate_tlv_bytes(heap_bytes).expect("validate heap tlv bytes");
    assert_eq!(tlv_view.type_id, PointerType::NoritoBytes);
    let decoded: scode::RegisterSmartContractBytes =
        CoreHost::decode_tlv_typed(&vm, ptr, PointerType::NoritoBytes)
            .expect("decode heap register request");
    assert_eq!(decoded, request);
    vm.set_register(10, ptr);

    let expected = InstructionBox::from(request.clone());
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_REGISTER_SMART_CONTRACT_BYTES,
        expected,
    );
}

#[test]
fn register_contract_bytes_syscall_rejects_unowned_tlv_regions() {
    let authority = AccountId::of(checked_public_key());
    let request = scode::RegisterSmartContractBytes {
        code_hash: IrohaHash::new(b"unowned-bytecode"),
        code: vec![0xAA, 0xBB, 0xCC],
    };
    let payload = norito::to_bytes(&request).expect("encode request");
    let tlv = make_tlv(PointerType::NoritoBytes as u16, &payload);

    for (label, pointer) in [
        ("unallocated heap", ivm::Memory::HEAP_START),
        ("output", ivm::Memory::OUTPUT_START),
        ("stack", ivm::Memory::STACK_START),
    ] {
        let mut vm = ivm::IVM::new(1_000);
        vm.store_bytes(pointer, &tlv)
            .unwrap_or_else(|error| panic!("store {label} fixture: {error:?}"));
        vm.set_register(10, pointer);
        let mut host = local_contract_host(authority.clone());

        assert!(
            matches!(
                host.syscall(
                    ivm::syscalls::SYSCALL_REGISTER_SMART_CONTRACT_BYTES,
                    &mut vm,
                ),
                Err(ivm::VMError::NoritoInvalid)
            ),
            "{label} must not be accepted as pointer-ABI provenance"
        );
        assert!(host.queued.is_empty());
    }

    let mut vm = ivm::IVM::new(1_000);
    let mut code = ivm::encoding::wide::encode_halt().to_le_bytes().to_vec();
    let pointer = u64::try_from(code.len()).expect("code offset fits u64");
    code.extend_from_slice(&tlv);
    vm.load_code(&code).expect("load arbitrary code bytes");
    vm.set_register(10, pointer);
    let mut host = local_contract_host(authority.clone());
    assert!(matches!(
        host.syscall(
            ivm::syscalls::SYSCALL_REGISTER_SMART_CONTRACT_BYTES,
            &mut vm,
        ),
        Err(ivm::VMError::NoritoInvalid)
    ));
    assert!(host.queued.is_empty());

    let mut partial_vm = ivm::IVM::new(1_000);
    let owned_tlv_bytes = tlv
        .len()
        .checked_sub(8)
        .expect("request envelope exceeds one HEAP alignment unit");
    let partial_pointer = partial_vm
        .alloc_heap(u64::try_from(owned_tlv_bytes).expect("partial TLV length fits u64"))
        .expect("allocate truncated heap ownership");
    partial_vm
        .store_bytes(partial_pointer, &tlv)
        .expect("store across unowned heap boundary");
    partial_vm.set_register(10, partial_pointer);
    let mut host = local_contract_host(authority.clone());
    assert!(matches!(
        host.syscall(
            ivm::syscalls::SYSCALL_REGISTER_SMART_CONTRACT_BYTES,
            &mut partial_vm,
        ),
        Err(ivm::VMError::NoritoInvalid)
    ));
    assert!(host.queued.is_empty());

    let mut corrupted = tlv.clone();
    let last = corrupted.len() - 1;
    corrupted[last] ^= 1;
    for (label, envelope, expected) in [
        (
            "wrong pointer type",
            make_tlv(PointerType::Blob as u16, &payload),
            ivm::VMError::NoritoInvalid,
        ),
        (
            "corrupted payload hash",
            corrupted,
            ivm::VMError::NoritoInvalid,
        ),
        (
            "malformed Norito payload",
            make_tlv(PointerType::NoritoBytes as u16, b"not a request"),
            ivm::VMError::DecodeError,
        ),
    ] {
        let mut vm = ivm::IVM::new(1_000);
        let pointer = vm
            .alloc_host_tlv(&envelope)
            .unwrap_or_else(|error| panic!("allocate {label} fixture: {error:?}"));
        vm.set_register(10, pointer);
        let mut host = local_contract_host(authority.clone());
        assert_eq!(
            host.syscall(
                ivm::syscalls::SYSCALL_REGISTER_SMART_CONTRACT_BYTES,
                &mut vm,
            ),
            Err(expected),
            "{label} must fail closed"
        );
        assert!(host.queued.is_empty());
    }
}

#[test]
fn activate_contract_instance_syscall_queues_instruction() {
    let (mut host, mut vm) = local_contract_host_vm(1_000);

    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &host.authority,
        0,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let request = scode::ActivateContractInstance {
        contract_address,
        code_hash: IrohaHash::new(b"payments-code"),
    };
    let payload = norito::to_bytes(&request).expect("encode request");
    preload_input_tlv(&mut vm, PointerType::NoritoBytes, &payload);

    let expected = InstructionBox::from(request.clone());
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ACTIVATE_CONTRACT_INSTANCE,
        expected,
    );
}

#[test]
fn deactivate_contract_instance_syscall_queues_instruction() {
    let (mut host, mut vm) = local_contract_host_vm(1_000);

    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &host.authority,
        1,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let request = scode::DeactivateContractInstance {
        contract_address,
        reason: Some("compromised deployment".to_owned()),
    };
    let payload = norito::to_bytes(&request).expect("encode request");
    preload_input_tlv(&mut vm, PointerType::NoritoBytes, &payload);

    let expected = InstructionBox::from(request.clone());
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_DEACTIVATE_CONTRACT_INSTANCE,
        expected,
    );
}

#[test]
fn lifecycle_hooks_reject_direct_binding_syscalls_before_metering() {
    let authority = (*ALICE_ID).clone();
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        211,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let activate = scode::ActivateContractInstance {
        contract_address: contract_address.clone(),
        code_hash: IrohaHash::new(b"self-activation-code"),
    };
    let deactivate = scode::DeactivateContractInstance {
        contract_address: contract_address.clone(),
        reason: Some("self-deactivation attempt".to_owned()),
    };
    let requests = [
        (
            ivm_sys::SYSCALL_ACTIVATE_CONTRACT_INSTANCE,
            norito::to_bytes(&activate).expect("encode activation"),
        ),
        (
            ivm_sys::SYSCALL_DEACTIVATE_CONTRACT_INSTANCE,
            norito::to_bytes(&deactivate).expect("encode deactivation"),
        ),
    ];

    for entrypoint in ["hajimari", "始まり", "kaizen", "改善"] {
        for (syscall, payload) in &requests {
            let mut host = CoreHost::new(authority.clone());
            host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
                contract_address: contract_address.clone(),
                contract_subject: contract_address.subject_id(),
                contract_alias: None,
                entrypoint: entrypoint.to_owned(),
            }));
            let mut vm = IVM::new(1_000);
            let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, payload);
            vm.set_register(10, pointer);
            let gas_before = vm.remaining_gas();

            assert_eq!(
                host.prepare_syscall(*syscall, &vm),
                Err(ivm::VMError::PermissionDenied),
                "{entrypoint} must fail during syscall preparation"
            );
            assert_eq!(vm.remaining_gas(), gas_before);
            assert_eq!(
                host.syscall(*syscall, &mut vm),
                Err(ivm::VMError::PermissionDenied),
                "{entrypoint} must also fail closed when the host is invoked directly"
            );
            assert_eq!(vm.remaining_gas(), gas_before);
            assert!(host.queued.is_empty());
        }
    }
}

#[test]
fn lifecycle_hooks_cannot_smuggle_binding_mutations_through_opaque_syscall() {
    let authority = (*ALICE_ID).clone();
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        212,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let instruction = InstructionBox::from(scode::ActivateContractInstance {
        contract_address: contract_address.clone(),
        code_hash: IrohaHash::new(b"opaque-self-activation-code"),
    });
    let payload = norito::to_bytes(&instruction).expect("encode opaque instruction");

    let mut exhausted_host = CoreHost::new(authority.clone());
    exhausted_host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
        contract_address: contract_address.clone(),
        contract_subject: contract_address.subject_id(),
        contract_alias: None,
        entrypoint: "hajimari".to_owned(),
    }));
    let mut exhausted_vm = IVM::new(0);
    exhausted_vm.set_register(10, u64::MAX);
    assert_eq!(
        exhausted_host.prepare_syscall(
            ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION,
            &exhausted_vm,
        ),
        Err(ivm::VMError::OutOfGas),
        "an unaffordable opaque call must fail before its invalid pointer is decoded"
    );
    assert!(exhausted_host.queued.is_empty());

    for entrypoint in ["hajimari", "始まり", "kaizen", "改善"] {
        let mut host = CoreHost::new(authority.clone());
        host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
            contract_address: contract_address.clone(),
            contract_subject: contract_address.subject_id(),
            contract_alias: None,
            entrypoint: entrypoint.to_owned(),
        }));
        let mut vm = IVM::new(1_000);
        let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
        vm.set_register(10, pointer);
        vm.set_register(
            11,
            ivm_sys::SMARTCONTRACT_INSTRUCTION_TAG_RECORD_SCCP_MESSAGE,
        );
        let gas_before = vm.remaining_gas();

        assert!(
            host.prepare_syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION, &vm)
                .is_ok(),
            "opaque instruction quotation must not decode attacker-controlled payloads"
        );
        assert_eq!(vm.remaining_gas(), gas_before);
        assert_eq!(
            host.syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION, &mut vm),
            Err(ivm::VMError::PermissionDenied)
        );
        assert_eq!(vm.remaining_gas(), gas_before);
        assert!(host.queued.is_empty());
    }
}

#[test]
fn remove_contract_bytes_syscall_queues_instruction() {
    let (mut host, mut vm) = local_contract_host_vm(1_000);

    let code_hash = IrohaHash::new(b"bytecode-image");
    let request = scode::RemoveSmartContractBytes {
        code_hash,
        reason: None,
    };
    let payload = norito::to_bytes(&request).expect("encode request");
    preload_input_tlv(&mut vm, PointerType::NoritoBytes, &payload);

    let expected = InstructionBox::from(request.clone());
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_REMOVE_SMART_CONTRACT_BYTES,
        expected,
    );
}

#[test]
fn register_account_syscall_queues_instruction() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let account: AccountId = fixture_account("bob");
    let payload = norito_blob(&account);
    let expected_account: AccountId = norito::decode_from_bytes(&payload).expect("decode account");
    let ptr = store_tlv(&mut vm, PointerType::AccountId, &payload);
    vm.set_register(10, ptr);

    let expected = InstructionBox::from(Register::account(Account::new(expected_account)));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_REGISTER_ACCOUNT,
        expected,
    );
}

#[test]
fn unregister_account_syscall_queues_instruction() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let account: AccountId = fixture_account("bob");
    let ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&account));
    vm.set_register(10, ptr);

    let expected = InstructionBox::from(Unregister::account(account));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_UNREGISTER_ACCOUNT,
        expected,
    );
}

#[test]
fn register_asset_syscall_queues_instruction() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let asset_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let payload = norito_blob(&asset_def);
    let expected_asset_def: AssetDefinitionId =
        norito::decode_from_bytes(&payload).expect("decode canonical asset definition id");
    let ptr = store_tlv(&mut vm, PointerType::AssetDefinitionId, &payload);
    vm.set_register(10, ptr);

    let expected_name = CoreHost::asset_definition_name_for_syscall(&expected_asset_def);
    let expected = InstructionBox::from(Register::asset_definition(
        AssetDefinition::numeric(expected_asset_def.clone()).with_name(expected_name),
    ));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_REGISTER_ASSET,
        expected,
    );
}

#[test]
fn unregister_asset_syscall_queues_instruction() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let asset_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let ptr = store_tlv(
        &mut vm,
        PointerType::AssetDefinitionId,
        &norito_blob(&asset_def),
    );
    vm.set_register(10, ptr);

    let expected = InstructionBox::from(Unregister::asset_definition(asset_def));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_UNREGISTER_ASSET,
        expected,
    );
}

#[test]
fn native_escrow_syscalls_queue_expected_instructions() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let escrow_name = Name::from_str("aitai_offer").expect("fixture escrow name");
    let escrow_id = CoreHost::escrow_id_from_name(&escrow_name);
    let asset_definition = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let amount = Quantity::from(42_u64);
    let buyer_amount = Quantity::from(25_u64);
    let seller_amount = Quantity::from(17_u64);
    let evidence_hashes = vec![Hash::new("receipt"), Hash::new("judgement")];

    let escrow_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&escrow_name));
    let asset_ptr = store_tlv(
        &mut vm,
        PointerType::AssetDefinitionId,
        &norito_blob(&asset_definition),
    );
    let amount_ptr = store_quantity(&mut vm, &amount);
    let buyer_amount_ptr = store_quantity(&mut vm, &buyer_amount);
    let seller_amount_ptr = store_quantity(&mut vm, &seller_amount);
    let evidence_ptr = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &norito_blob(&evidence_hashes),
    );
    let retired_blob_evidence_ptr =
        store_tlv(&mut vm, PointerType::Blob, &norito_blob(&evidence_hashes));

    vm.set_register(10, escrow_ptr);
    vm.set_register(11, asset_ptr);
    vm.set_register(12, amount_ptr);
    vm.set_register(13, evidence_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ESCROW_OPEN_OFFER,
        InstructionBox::from(OpenAssetEscrow {
            escrow_id: escrow_id.clone(),
            asset_definition,
            amount,
            evidence_hashes: evidence_hashes.clone(),
        }),
    );

    vm.set_register(10, escrow_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ESCROW_ACCEPT,
        InstructionBox::from(AcceptAssetEscrow {
            escrow_id: escrow_id.clone(),
        }),
    );

    vm.set_register(10, escrow_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ESCROW_MARK_PAYMENT_SENT,
        InstructionBox::from(MarkEscrowPaymentSent {
            escrow_id: escrow_id.clone(),
        }),
    );

    vm.set_register(10, escrow_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ESCROW_RELEASE,
        InstructionBox::from(ReleaseAssetEscrow {
            escrow_id: escrow_id.clone(),
        }),
    );

    vm.set_register(10, escrow_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ESCROW_CANCEL,
        InstructionBox::from(CancelAssetEscrow {
            escrow_id: escrow_id.clone(),
        }),
    );

    vm.set_register(10, escrow_ptr);
    vm.set_register(11, evidence_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ESCROW_OPEN_DISPUTE,
        InstructionBox::from(OpenEscrowDispute {
            escrow_id: escrow_id.clone(),
            evidence_hashes: evidence_hashes.clone(),
        }),
    );

    vm.set_register(10, escrow_ptr);
    vm.set_register(11, buyer_amount_ptr);
    vm.set_register(12, seller_amount_ptr);
    vm.set_register(13, evidence_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ESCROW_RESOLVE_DISPUTE,
        InstructionBox::from(ResolveEscrowDispute {
            escrow_id,
            buyer_amount,
            seller_amount,
            evidence_hashes,
        }),
    );

    let legacy_amount_ptr = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &norito_blob(&Numeric::from(42_u64)),
    );
    vm.set_register(10, escrow_ptr);
    vm.set_register(11, asset_ptr);
    vm.set_register(12, legacy_amount_ptr);
    vm.set_register(13, 0);
    assert!(matches!(
        host.syscall(ivm::syscalls::SYSCALL_ESCROW_OPEN_OFFER, &mut vm),
        Err(ivm::VMError::NoritoInvalid)
    ));
    assert!(host.queued.is_empty());

    vm.set_register(10, escrow_ptr);
    vm.set_register(11, legacy_amount_ptr);
    vm.set_register(12, seller_amount_ptr);
    vm.set_register(13, 0);
    assert!(matches!(
        host.syscall(ivm::syscalls::SYSCALL_ESCROW_RESOLVE_DISPUTE, &mut vm),
        Err(ivm::VMError::NoritoInvalid)
    ));
    assert!(host.queued.is_empty());

    vm.set_register(10, escrow_ptr);
    vm.set_register(11, retired_blob_evidence_ptr);
    assert!(matches!(
        host.syscall(ivm::syscalls::SYSCALL_ESCROW_OPEN_DISPUTE, &mut vm),
        Err(ivm::VMError::NoritoInvalid)
    ));
    assert_eq!(vm.register(11), retired_blob_evidence_ptr);
    assert!(host.queued.is_empty());
}

#[test]
fn native_anonymous_escrow_syscalls_queue_expected_instructions() {
    fn proof_attachment(tag: &str) -> ProofAttachment {
        let backend: iroha_schema::Ident = "halo2/ipa/poly-open".into();
        ProofAttachment::new_ref(
            backend.clone(),
            ProofBox::new(backend.clone(), tag.as_bytes().to_vec()),
            VerifyingKeyId::new(backend.as_str(), tag),
        )
    }

    let (mut host, mut vm) = test_host_vm(2_000);

    let escrow_name = Name::from_str("anonymous_aitai_offer").expect("fixture escrow name");
    let escrow_id = CoreHost::escrow_id_from_name(&escrow_name);
    let asset_definition = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let evidence_hashes = vec![Hash::new("receipt"), Hash::new("judgement")];
    let escrow_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&escrow_name));
    let evidence_ptr = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &norito_blob(&evidence_hashes),
    );

    let open = OpenAnonymousAssetEscrow::with_evidence_hashes(
        escrow_id.clone(),
        asset_definition,
        vec![[0x11; 32]],
        [0x22; 32],
        proof_attachment("open"),
        Some([0x33; 32]),
        evidence_hashes.clone(),
    );
    let release = ReleaseAnonymousAssetEscrow::new(
        escrow_id.clone(),
        vec![[0x44; 32]],
        vec![[0x55; 32]],
        proof_attachment("release"),
        Some([0x66; 32]),
    );
    let cancel = CancelAnonymousAssetEscrow::new(
        escrow_id.clone(),
        vec![[0x77; 32]],
        vec![[0x88; 32]],
        proof_attachment("cancel"),
        None,
    );
    let resolve = ResolveAnonymousEscrowDispute::with_evidence_hashes(
        escrow_id.clone(),
        vec![[0x99; 32]],
        vec![[0xAA; 32]],
        vec![[0xBB; 32]],
        proof_attachment("resolve"),
        Some([0xCC; 32]),
        evidence_hashes.clone(),
    );

    let open_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &norito_blob(&open));
    let release_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &norito_blob(&release));
    let cancel_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &norito_blob(&cancel));
    let resolve_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &norito_blob(&resolve));

    vm.set_register(10, open_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ANONYMOUS_ESCROW_OPEN_OFFER,
        InstructionBox::from(open),
    );

    vm.set_register(10, escrow_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ANONYMOUS_ESCROW_ACCEPT,
        InstructionBox::from(AcceptAnonymousAssetEscrow {
            escrow_id: escrow_id.clone(),
        }),
    );

    vm.set_register(10, escrow_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ANONYMOUS_ESCROW_MARK_PAYMENT_SENT,
        InstructionBox::from(MarkAnonymousEscrowPaymentSent {
            escrow_id: escrow_id.clone(),
        }),
    );

    vm.set_register(10, release_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ANONYMOUS_ESCROW_RELEASE,
        InstructionBox::from(release),
    );

    vm.set_register(10, cancel_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ANONYMOUS_ESCROW_CANCEL,
        InstructionBox::from(cancel),
    );

    vm.set_register(10, escrow_ptr);
    vm.set_register(11, evidence_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ANONYMOUS_ESCROW_OPEN_DISPUTE,
        InstructionBox::from(OpenAnonymousEscrowDispute {
            escrow_id: escrow_id.clone(),
            evidence_hashes,
        }),
    );

    vm.set_register(10, resolve_ptr);
    assert_queued_then_clear(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_ANONYMOUS_ESCROW_RESOLVE_DISPUTE,
        InstructionBox::from(resolve),
    );
}

#[test]
fn register_peer_syscall_queues_instruction() {
    crate::test_alias::ensure();
    let (mut host, mut vm) = test_host_vm(1_000);

    let peer_id = checked_peer_id();
    let request = RegisterPeerWithPop::new(peer_id, vec![0xAB, 0xCD]);
    let json = Json::new(request.clone());
    let ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&json));
    vm.set_register(10, ptr);

    let expected = InstructionBox::from(request);
    assert_queued(&mut host, &mut vm, ivm_sys::SYSCALL_REGISTER_PEER, expected);
}

#[test]
fn register_peer_syscall_accepts_object_peer() {
    crate::test_alias::ensure();
    let (mut host, mut vm) = test_host_vm(1_000);

    let peer_id = checked_peer_id();
    let mut peer_map = BTreeMap::new();
    peer_map.insert(
        "public_key".to_string(),
        norito::json::Value::String(peer_id.public_key().to_string()),
    );
    let mut request_map = BTreeMap::new();
    request_map.insert("peer".to_string(), norito::json::Value::Object(peer_map));
    request_map.insert(
        "pop".to_string(),
        norito::json::Value::Array(vec![
            norito::json::Value::from(0xAB_u64),
            norito::json::Value::from(0xCD_u64),
        ]),
    );
    let json = Json::from(&norito::json::Value::Object(request_map));
    let ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&json));
    vm.set_register(10, ptr);

    let expected = InstructionBox::from(RegisterPeerWithPop::new(peer_id, vec![0xAB, 0xCD]));
    assert_queued(&mut host, &mut vm, ivm_sys::SYSCALL_REGISTER_PEER, expected);
}

#[test]
fn unregister_peer_syscall_queues_instruction() {
    crate::test_alias::ensure();
    let (mut host, mut vm) = test_host_vm(1_000);

    let peer_id = checked_peer_id();
    let json = Json::new(peer_id.clone());
    let ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&json));
    vm.set_register(10, ptr);

    let expected = InstructionBox::from(Unregister::peer(peer_id));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_UNREGISTER_PEER,
        expected,
    );
}

fn soracloud_read_config_request() -> SoracloudHostRequestEnvelopeV1 {
    SoracloudHostRequestEnvelopeV1 {
        schema_version: SORACLOUD_HOST_REQUEST_VERSION_V1,
        operation: SoracloudHostOperationV1::ReadConfig,
        payload: SoracloudHostRequestPayloadV1::ReadConfig(
            iroha_data_model::soracloud::SoracloudReadConfigRequestV1 {
                config_name: "runtime".to_owned(),
            },
        ),
    }
}

#[test]
fn soracloud_syscalls_validate_request_then_reject_until_runtime_bound() {
    let (mut host, mut vm) = test_host_vm(1_000);
    let request = soracloud_read_config_request();
    let request_bytes = norito_blob(&request);
    let request_ptr = store_tlv(&mut vm, PointerType::SoracloudRequest, &request_bytes);
    vm.set_register(10, request_ptr);

    let quote = host
        .prepare_syscall(ivm::syscalls::SYSCALL_SORACLOUD_READ_CONFIG, &vm)
        .expect("quote Soracloud runtime rejection");
    let err = host
        .syscall(ivm::syscalls::SYSCALL_SORACLOUD_READ_CONFIG, &mut vm)
        .expect_err("Soracloud runtime host is not bound in CoreHostImpl");
    assert!(matches!(
        err.as_unmetered(),
        ivm::VMError::NotImplemented { syscall }
            if *syscall == ivm::syscalls::SYSCALL_SORACLOUD_READ_CONFIG
    ));
    assert_eq!(
        err.metered_gas(),
        Some(ivm::gas::syscall_byte_gas(
            ivm::gas::G_SORACLOUD,
            request_bytes.len(),
            0,
        ))
    );
    assert_eq!(err.metered_gas(), Some(quote));
    assert!(host.queued.is_empty());
}

#[test]
fn soracloud_syscalls_reject_wrong_pointer_type() {
    let (mut host, mut vm) = test_host_vm(1_000);
    let request = soracloud_read_config_request();
    let request_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &norito_blob(&request));
    vm.set_register(10, request_ptr);

    assert!(matches!(
        host.prepare_syscall(ivm::syscalls::SYSCALL_SORACLOUD_READ_CONFIG, &vm),
        Err(ivm::VMError::NoritoInvalid)
    ));
    let err = host
        .syscall(ivm::syscalls::SYSCALL_SORACLOUD_READ_CONFIG, &mut vm)
        .expect_err("wrong pointer type must fail before runtime rejection");
    assert!(matches!(err, ivm::VMError::NoritoInvalid));
    assert!(host.queued.is_empty());
}

#[test]
fn soracloud_syscalls_reject_operation_mismatch() {
    let (mut host, mut vm) = test_host_vm(1_000);
    let request_ptr = store_tlv(
        &mut vm,
        PointerType::SoracloudRequest,
        &norito_blob(&soracloud_read_config_request()),
    );
    vm.set_register(10, request_ptr);

    let err = host
        .syscall(ivm::syscalls::SYSCALL_SORACLOUD_READ_SECRET, &mut vm)
        .expect_err("operation mismatch must fail before runtime rejection");
    assert!(matches!(err, ivm::VMError::DecodeError));
    assert!(host.queued.is_empty());
}

#[test]
fn soracloud_syscalls_reject_zero_prehash_request_digest_before_runtime_fallback() {
    let (mut host, mut vm) = test_host_vm(1_000);
    let request = SoracloudHostRequestEnvelopeV1 {
        schema_version: SORACLOUD_HOST_REQUEST_VERSION_V1,
        operation: SoracloudHostOperationV1::EgressFetch,
        payload: SoracloudHostRequestPayloadV1::EgressFetch(SoracloudEgressFetchRequestV1 {
            url: "https://example.invalid/runtime.bin".to_owned(),
            max_bytes: 1024,
            expected_hash: Some(Hash::prehashed([0; Hash::LENGTH])),
        }),
    };
    let request_ptr = store_tlv(
        &mut vm,
        PointerType::SoracloudRequest,
        &norito_blob(&request),
    );
    vm.set_register(10, request_ptr);

    let err = host
        .syscall(ivm::syscalls::SYSCALL_SORACLOUD_EGRESS_FETCH, &mut vm)
        .expect_err("placeholder digest must fail request validation before runtime fallback");
    assert!(matches!(err, ivm::VMError::DecodeError));
    assert!(host.queued.is_empty());
}

fn assert_create_role_syscall_queues_instruction(authority: AccountId) {
    let mut vm = ivm::IVM::new(1_000);
    let mut host = CoreHost::new(authority.clone());

    let role_name: Name = "auditor".parse().unwrap();
    let perms_json = Json::new(vec!["read_assets".to_string()]);

    let name_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&role_name));
    let perms_ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&perms_json));
    vm.set_register(10, name_ptr);
    vm.set_register(11, perms_ptr);

    let mut role = Role::new(RoleId::new(role_name), authority);
    role = role.add_permission(Permission::new("read_assets".to_string(), Json::new(())));
    let expected = InstructionBox::from(Register::role(role));
    assert_queued(&mut host, &mut vm, ivm_sys::SYSCALL_CREATE_ROLE, expected);
}

#[test]
fn create_role_syscall_queues_instruction_alias() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    assert_create_role_syscall_queues_instruction(authority);
}

#[test]
fn create_role_syscall_queues_instruction_account_id() {
    let authority = ALICE_ID.clone();
    assert_create_role_syscall_queues_instruction(authority);
}

#[test]
fn delete_role_syscall_queues_instruction() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let role_name: Name = "auditor".parse().unwrap();
    let name_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&role_name));
    vm.set_register(10, name_ptr);

    let expected = InstructionBox::from(Unregister::role(RoleId::new(role_name)));
    assert_queued(&mut host, &mut vm, ivm_sys::SYSCALL_DELETE_ROLE, expected);
}

#[test]
fn grant_role_syscall_queues_instruction() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let account: AccountId = fixture_account("bob");
    let role_name: Name = "auditor".parse().unwrap();
    let account_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&account));
    let role_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&role_name));
    vm.set_register(10, account_ptr);
    vm.set_register(11, role_ptr);

    let expected = InstructionBox::from(Grant::account_role(RoleId::new(role_name), account));
    assert_queued(&mut host, &mut vm, ivm_sys::SYSCALL_GRANT_ROLE, expected);
}

#[test]
fn revoke_role_syscall_queues_instruction() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let account: AccountId = fixture_account("bob");
    let role_name: Name = "auditor".parse().unwrap();
    let account_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&account));
    let role_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&role_name));
    vm.set_register(10, account_ptr);
    vm.set_register(11, role_ptr);

    let expected = InstructionBox::from(Revoke::account_role(RoleId::new(role_name), account));
    assert_queued(&mut host, &mut vm, ivm_sys::SYSCALL_REVOKE_ROLE, expected);
}

#[test]
fn grant_permission_syscall_queues_instruction() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let account: AccountId = fixture_account("bob");
    let perm_name: Name = "read_assets".parse().unwrap();
    let account_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&account));
    let perm_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&perm_name));
    vm.set_register(10, account_ptr);
    vm.set_register(11, perm_ptr);

    let expected = InstructionBox::from(Grant::account_permission(
        Permission::new(perm_name.as_ref().to_string(), Json::new(())),
        account,
    ));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_GRANT_PERMISSION,
        expected,
    );
}

#[test]
fn revoke_permission_syscall_queues_instruction_from_json() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let account: AccountId = fixture_account("bob");
    let permission = Permission::new("transfer_asset".to_string(), Json::new(()));
    let perm_json = Json::new(permission.clone());
    let account_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&account));
    let perm_ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&perm_json));
    vm.set_register(10, account_ptr);
    vm.set_register(11, perm_ptr);

    let expected = InstructionBox::from(Revoke::account_permission(permission, account));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_REVOKE_PERMISSION,
        expected,
    );
}

#[test]
fn add_signatory_syscall_queues_instruction() {
    crate::test_alias::ensure();
    let (mut host, mut vm) = test_host_vm(1_000);

    let account: AccountId = fixture_account("bob");
    let public_key = checked_public_key();
    let pk_json = Json::new(public_key.clone());
    let account_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&account));
    let pk_ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&pk_json));
    vm.set_register(10, account_ptr);
    vm.set_register(11, pk_ptr);

    let expected = InstructionBox::from(AddSignatory::new(account, public_key));
    assert_queued(&mut host, &mut vm, ivm_sys::SYSCALL_ADD_SIGNATORY, expected);
}

#[test]
fn remove_signatory_syscall_queues_instruction() {
    crate::test_alias::ensure();
    let (mut host, mut vm) = test_host_vm(1_000);

    let account: AccountId = fixture_account("bob");
    let public_key = checked_public_key();
    let pk_json = Json::new(public_key.clone());
    let account_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&account));
    let pk_ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&pk_json));
    vm.set_register(10, account_ptr);
    vm.set_register(11, pk_ptr);

    let expected = InstructionBox::from(RemoveSignatory::new(account, public_key));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_REMOVE_SIGNATORY,
        expected,
    );
}

#[test]
fn remove_signatory_syscall_accepts_object_public_key() {
    crate::test_alias::ensure();
    let (mut host, mut vm) = test_host_vm(1_000);

    let account: AccountId = fixture_account("bob");
    let public_key = checked_public_key();
    let mut key_map = BTreeMap::new();
    key_map.insert(
        "public_key".to_string(),
        norito::json::Value::String(public_key.to_string()),
    );
    let pk_json = Json::from(&norito::json::Value::Object(key_map));
    let account_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&account));
    let pk_ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&pk_json));
    vm.set_register(10, account_ptr);
    vm.set_register(11, pk_ptr);

    let expected = InstructionBox::from(RemoveSignatory::new(account, public_key));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_REMOVE_SIGNATORY,
        expected,
    );
}

#[test]
fn set_account_quorum_syscall_queues_instruction() {
    crate::test_alias::ensure();
    let (mut host, mut vm) = test_host_vm(1_000);

    let account: AccountId = fixture_account("bob");
    let quorum = NonZeroU16::new(2).expect("non-zero quorum");
    let account_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&account));
    vm.set_register(10, account_ptr);
    vm.set_register(11, quorum.get().into());

    let expected = InstructionBox::from(SetAccountQuorum::new(account, quorum));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_SET_ACCOUNT_QUORUM,
        expected,
    );
}

#[test]
fn create_trigger_syscall_queues_instruction() {
    let mut vm = ivm::IVM::new(1_000);
    let authority = ALICE_ID.clone();
    let mut host = CoreHost::new(authority.clone());

    let trigger_id: TriggerId = "trigger_base64".parse().unwrap();
    let trigger = Trigger::new(
        trigger_id.clone(),
        Action::new(
            vec![InstructionBox::from(Log::new(
                Level::INFO,
                "noop".to_owned(),
            ))],
            Repeats::Exactly(1),
            authority.clone(),
            DataEventFilter::Any,
        ),
    );
    let json = Json::new(trigger.clone());
    let ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&json));
    vm.set_register(10, ptr);

    let expected = InstructionBox::from(Register::trigger(trigger));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_CREATE_TRIGGER,
        expected,
    );
}

#[test]
fn create_trigger_syscall_object_spec_queues_instruction() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(1_000);
    let authority = ALICE_ID.clone();
    let mut host = CoreHost::new(authority.clone());

    let (spec, expected) =
        object_trigger_fixture(&authority, "trigger_object".parse().unwrap(), false);

    let ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&spec));
    vm.set_register(10, ptr);
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_CREATE_TRIGGER,
        expected,
    );
}

#[test]
fn create_trigger_syscall_object_spec_defaults_metadata_and_filter() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(1_000);
    let authority = ALICE_ID.clone();
    let mut host = CoreHost::new(authority.clone());

    let (spec, expected) =
        object_trigger_fixture(&authority, "trigger_object_fallback".parse().unwrap(), true);

    let ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&spec));
    vm.set_register(10, ptr);
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_CREATE_TRIGGER,
        expected,
    );
}

#[test]
fn create_trigger_syscall_rejects_mismatched_filter_authority() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(1_000);
    let action_authority = ALICE_ID.clone();
    let filter_authority = BOB_ID.clone();
    let mut host = CoreHost::new(action_authority.clone());

    let action = SpecializedAction::new(
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "must not be queued".to_owned(),
        ))],
        Repeats::Exactly(1),
        filter_authority.clone(),
        EventFilterBox::ExecuteTrigger(
            ExecuteTriggerEventFilter::new().under_authority(filter_authority),
        ),
    );
    let mut action_value = norito::json::to_value(&action).expect("serialize specialized action");
    match &mut action_value {
        norito::json::Value::Object(map) => {
            map.insert(
                "authority".to_owned(),
                norito::json::to_value(&action_authority)
                    .expect("serialize mismatched action authority"),
            );
        }
        _ => panic!("expected action object"),
    }

    let trigger_id: TriggerId = "trigger_authority_mismatch".parse().unwrap();
    let mut map = BTreeMap::new();
    map.insert(
        "id".to_owned(),
        norito::json::Value::String(trigger_id.to_string()),
    );
    map.insert("action".to_owned(), action_value);
    let spec = Json::from(&norito::json::Value::Object(map));
    let ptr = store_tlv(&mut vm, PointerType::Json, &norito_blob(&spec));
    vm.set_register(10, ptr);

    let result = host.syscall(ivm::syscalls::SYSCALL_CREATE_TRIGGER, &mut vm);

    assert_eq!(result, Err(ivm::VMError::DecodeError));
    assert!(
        host.queued.is_empty(),
        "an invalid trigger action must not leave queued effects"
    );
}

#[test]
fn remove_trigger_syscall_queues_instruction() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let name: Name = "drop_me".parse().unwrap();
    let ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&name));
    vm.set_register(10, ptr);

    let expected = InstructionBox::from(Unregister::trigger(TriggerId::new(name)));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_REMOVE_TRIGGER,
        expected,
    );
}

#[test]
fn set_trigger_enabled_syscall_queues_instruction() {
    let (mut host, mut vm) = test_host_vm(1_000);

    let name: Name = "toggle_me".parse().unwrap();
    let ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&name));
    vm.set_register(10, ptr);
    vm.set_register(11, 1);

    let key: Name = TRIGGER_ENABLED_METADATA_KEY
        .parse()
        .expect("valid metadata key");
    let expected = InstructionBox::from(SetKeyValue::trigger(
        TriggerId::new(name),
        key,
        Json::from(true),
    ));
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_SET_TRIGGER_ENABLED,
        expected,
    );
}

#[test]
fn quantity_decoder_requires_nominal_canonical_payloads() {
    let mut vm = IVM::new(10_000);
    let canonical: Quantity = "1.25".parse().expect("canonical quantity");
    let canonical_ptr = store_quantity(&mut vm, &canonical);
    assert_eq!(
        CoreHost::decode_quantity(&vm, canonical_ptr).expect("decode canonical amount"),
        canonical
    );

    let wrong_type_ptr = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &norito_blob(&Numeric::new(125_u32, 2)),
    );
    assert!(matches!(
        CoreHost::decode_quantity(&vm, wrong_type_ptr),
        Err(ivm::VMError::NoritoInvalid)
    ));

    for (mantissa, scale, expected) in [
        (
            &[10_u8][..],
            1_u8,
            iroha_primitives::numeric_abi::NumericAbiError::NonCanonicalDecimal,
        ),
        (
            &[0xff_u8][..],
            0_u8,
            iroha_primitives::numeric_abi::NumericAbiError::NegativeQuantity,
        ),
    ] {
        let mut body = Vec::with_capacity(4 + mantissa.len() + 1);
        body.extend_from_slice(
            &u32::try_from(mantissa.len())
                .expect("malformed fixture mantissa length fits u32")
                .to_le_bytes(),
        );
        body.extend_from_slice(mantissa);
        body.push(scale);
        let frame = norito::core::frame_bare_with_header_flags::<QuantityValueV1>(&body, 0)
            .expect("schema-correct malformed quantity frame");
        assert_eq!(QuantityValueV1::decode_frame(&frame), Err(expected));
        let ptr = store_tlv(&mut vm, PointerType::Quantity, &frame);
        assert!(matches!(
            CoreHost::decode_quantity(&vm, ptr),
            Err(ivm::VMError::DecodeError)
        ));
    }
}

#[test]
fn mint_asset_syscall_returns_metered_gas() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(1_000);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority.clone());
    vm.load_program(&ivm::ProgramMetadata::default().encode())
        .expect("load header");

    let account_payload = norito::to_bytes(&authority).expect("encode account");
    let account_tlv = make_tlv(PointerType::AccountId as u16, &account_payload);
    let asset_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_payload = norito::to_bytes(&asset_def).expect("encode asset definition");
    let asset_tlv = make_tlv(PointerType::AssetDefinitionId as u16, &asset_payload);
    let amount = Quantity::from(5u64);
    let amount_tlv = make_tlv(PointerType::Quantity as u16, &quantity_frame(&amount));

    vm.memory
        .preload_input(0, &account_tlv)
        .expect("preload account");
    vm.memory
        .preload_input(256, &asset_tlv)
        .expect("preload asset def");
    vm.memory
        .preload_input(512, &amount_tlv)
        .expect("preload amount");
    vm.set_register(10, ivm::Memory::INPUT_START);
    vm.set_register(11, ivm::Memory::INPUT_START + 256);
    vm.set_register(12, ivm::Memory::INPUT_START + 512);

    let gas = host
        .syscall(ivm::syscalls::SYSCALL_MINT_ASSET, &mut vm)
        .expect("mint syscall");
    let asset_id = AssetId::of(asset_def, authority);
    let isi = Mint::asset_quantity(5u64, asset_id);
    let expected = crate::gas::meter_instruction(&InstructionBox::from(MintBox::from(isi)));
    assert_eq!(gas, expected);
}

#[test]
fn mint_asset_syscall_accepts_allocated_heap_quantity_tlv() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(1_000);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority.clone());
    let account_ptr = store_tlv(
        &mut vm,
        PointerType::AccountId,
        &norito::to_bytes(&authority).expect("encode account"),
    );
    let asset_def = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("asset name"),
    );
    let asset_ptr = store_tlv(
        &mut vm,
        PointerType::AssetDefinitionId,
        &norito::to_bytes(&asset_def).expect("encode asset definition"),
    );
    let amount = Quantity::from(5_u64);
    let amount_tlv = make_tlv(PointerType::Quantity as u16, &quantity_frame(&amount));
    let amount_ptr = vm
        .alloc_heap(u64::try_from(amount_tlv.len()).expect("amount TLV length fits u64"))
        .expect("allocate amount TLV in heap");
    vm.store_bytes(amount_ptr, &amount_tlv)
        .expect("store amount TLV in allocated heap");
    vm.set_register(10, account_ptr);
    vm.set_register(11, asset_ptr);
    vm.set_register(12, amount_ptr);

    host.syscall(ivm::syscalls::SYSCALL_MINT_ASSET, &mut vm)
        .expect("mint with heap-backed quantity");

    let asset_id = AssetId::of(asset_def, authority);
    let expected = InstructionBox::from(MintBox::from(Mint::asset_quantity(amount, asset_id)));
    assert_eq!(host.queued, vec![expected]);
}

#[test]
fn mint_asset_syscall_rejects_null_amount_pointer_without_trigger_fallback() {
    let mut vm = ivm::IVM::new(1_000);
    let authority = ALICE_ID.clone();
    let args = Json::new(norito::json!({"val": 42}));
    let mut host: CoreHost = CoreHostImpl::with_accounts_and_args(
        authority.clone(),
        Arc::new(vec![authority.clone()]),
        args,
    );
    vm.load_program(&ivm::ProgramMetadata::default().encode())
        .expect("load header");

    let account_payload = norito::to_bytes(&authority).expect("encode account");
    let account_tlv = make_tlv(PointerType::AccountId as u16, &account_payload);
    let asset_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_payload = norito::to_bytes(&asset_def).expect("encode asset definition");
    let asset_tlv = make_tlv(PointerType::AssetDefinitionId as u16, &asset_payload);

    vm.memory
        .preload_input(0, &account_tlv)
        .expect("preload account");
    vm.memory
        .preload_input(256, &asset_tlv)
        .expect("preload asset def");
    vm.set_register(10, ivm::Memory::INPUT_START);
    vm.set_register(11, ivm::Memory::INPUT_START + 256);
    vm.set_register(12, 0);

    assert!(
        host.syscall(ivm::syscalls::SYSCALL_MINT_ASSET, &mut vm)
            .is_err(),
        "null must never select or decode an out-of-band JSON amount"
    );
    assert!(host.queued.is_empty());
}

#[test]
fn unknown_syscall_is_rejected_by_policy() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(10_000);
    let mut host = CoreHost::new(fixture_account("alice"));
    // Pick a syscall number outside allowed/known ranges.
    const UNKNOWN_SYSCALL: u32 = u32::MAX;
    let res = host.syscall(UNKNOWN_SYSCALL, &mut vm);
    assert!(matches!(
        res,
        Err(ivm::VMError::UnknownSyscall(UNKNOWN_SYSCALL))
    ));
}

#[test]
fn tlv_wrong_type_id_is_rejected() {
    crate::test_alias::ensure();
    // Build a program that calls SYSCALL_NFT_SET_METADATA and pass a TLV with wrong type for key
    let mut vm = IVM::new(1_000_000);
    let owner: AccountId = fixture_account("alice");
    let mut host = CoreHost::with_accounts(owner.clone(), Arc::new(vec![owner.clone()]));
    host.set_local_contract_debug_execution();
    vm.set_host(host);
    // Minimal program: HALT, but we only exercise host.validate_tlv via manual call
    let code = [ivm::encoding::wide::encode_halt().to_le_bytes()].concat();
    let program = build_program(&code, 0);
    vm.load_program(&program).unwrap();
    // Prepare TLVs: nft_id (correct), key (WRONG: Json instead of Name), value (Json)
    let nft_id = NftId::of(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "n1".parse().unwrap(),
    );
    let key: iroha_data_model::name::Name = "k".parse().unwrap();
    let value = iroha_primitives::json::Json::new("v");
    let nft_blob = norito::to_bytes(&nft_id).expect("encode nft id");
    let key_blob = norito::to_bytes(&key).expect("encode name");
    let val_blob = norito::to_bytes(&value).expect("encode json");
    // type ids: AccountId=1, AssetDefinitionId=2, Name=3, Json=4, NftId=5 (see pointer_abi)
    let tlv_nft = make_tlv(0x0005, &nft_blob);
    let tlv_key_wrong = make_tlv(0x0004, &key_blob); // should be Name (0x0003)
    let tlv_val = make_tlv(0x0004, &val_blob);
    let mut off = 0u64;
    // Preload TLVs and set registers x10..x12
    vm.memory
        .preload_input(off, &tlv_nft)
        .expect("preload input");
    vm.set_register(10, ivm::Memory::INPUT_START + off);
    off += tlv_nft.len() as u64 + 8; // ensure alignment gap
    vm.memory
        .preload_input(off, &tlv_key_wrong)
        .expect("preload input");
    vm.set_register(11, ivm::Memory::INPUT_START + off);
    off += tlv_key_wrong.len() as u64 + 8;
    vm.memory
        .preload_input(off, &tlv_val)
        .expect("preload input");
    vm.set_register(12, ivm::Memory::INPUT_START + off);
    // Build a tiny program invoking the syscall and run it; expect a failure
    let code = [
        ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            u8::try_from(ivm::syscalls::SYSCALL_NFT_SET_METADATA).expect("syscall id fits in u8"),
        )
        .to_le_bytes(),
        ivm::encoding::wide::encode_halt().to_le_bytes(),
    ]
    .concat();
    let program = build_program(&code, 0);
    vm.load_program(&program).unwrap();
    let res = vm.run();
    assert!(
        matches!(res, Err(ivm::VMError::NoritoInvalid)),
        "expected NoritoInvalid, got {res:?}"
    );
}

#[test]
fn tlv_wrong_version_or_hash_is_rejected() {
    crate::test_alias::ensure();
    // Build a TLV with wrong version and with wrong hash and ensure validator rejects
    let mut vm = IVM::new(0);
    let owner: AccountId = fixture_account("alice");
    vm.set_host(CoreHost::with_accounts(
        owner.clone(),
        Arc::new(vec![owner.clone()]),
    ));
    let code = [ivm::encoding::wide::encode_halt().to_le_bytes()].concat();
    let program = build_program(&code, 0);
    vm.load_program(&program).unwrap();
    // payload is a Name
    let key: iroha_data_model::name::Name = "k".parse().unwrap();
    let key_blob = norito::to_bytes(&key).expect("encode key");
    // Wrong version
    let mut tlv_wrong_ver = Vec::new();
    tlv_wrong_ver.extend_from_slice(&0x0003u16.to_be_bytes());
    tlv_wrong_ver.push(2); // version=2 (should be 1)
    let key_len = u32::try_from(key_blob.len()).expect("encoded key length must fit into u32");
    tlv_wrong_ver.extend_from_slice(&key_len.to_be_bytes());
    tlv_wrong_ver.extend_from_slice(&key_blob);
    tlv_wrong_ver.extend_from_slice(&[0u8; 32]); // junk hash
    let mut off = 0u64;
    vm.memory
        .preload_input(off, &tlv_wrong_ver)
        .expect("preload input");
    let res = vm.memory.validate_tlv(ivm::Memory::INPUT_START + off);
    assert!(matches!(res, Err(ivm::VMError::NoritoInvalid)));

    // Wrong hash with correct header
    let mut tlv_wrong_hash = Vec::new();
    tlv_wrong_hash.extend_from_slice(&0x0003u16.to_be_bytes());
    tlv_wrong_hash.push(1); // version=1
    tlv_wrong_hash.extend_from_slice(&key_len.to_be_bytes());
    tlv_wrong_hash.extend_from_slice(&key_blob);
    let bad_hash = [0xAAu8; 32];
    tlv_wrong_hash.extend_from_slice(&bad_hash);
    off += 512;
    vm.memory
        .preload_input(off, &tlv_wrong_hash)
        .expect("preload input");
    let res2 = vm.memory.validate_tlv(ivm::Memory::INPUT_START + off);
    assert!(matches!(res2, Err(ivm::VMError::NoritoInvalid)));
}
