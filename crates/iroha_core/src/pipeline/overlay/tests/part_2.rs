fn program_with_literals(code: &[u8], literals: &[Vec<u8>]) -> Vec<u8> {
    let meta = ivm::ProgramMetadata {
        max_cycles: 10_000,
        ..Default::default()
    };
    let descriptor_bytes = literals
        .len()
        .checked_mul(core::mem::size_of::<u64>())
        .expect("literal descriptor table length fits");
    let data_offset = 16_usize
        .checked_add(descriptor_bytes)
        .expect("literal data offset fits");
    let data_len = literals
        .iter()
        .try_fold(0_usize, |len, literal| len.checked_add(literal.len()))
        .expect("literal data length fits");
    let post_pad = (4 - ((16 + descriptor_bytes + data_len) % 4)) % 4;
    let mut program = meta.encode();
    program.extend_from_slice(b"LTLB");
    program.extend_from_slice(
        &u32::try_from(literals.len())
            .expect("literal count fits")
            .to_le_bytes(),
    );
    program.extend_from_slice(
        &u32::try_from(post_pad)
            .expect("literal padding fits")
            .to_le_bytes(),
    );
    program.extend_from_slice(
        &u32::try_from(data_len)
            .expect("literal data length fits into u32")
            .to_le_bytes(),
    );
    let mut relative_offset = data_offset;
    for literal in literals {
        let descriptor = ivm::encode_literal_descriptor(
            ivm::LiteralKindV1::PointerTlv,
            u64::try_from(relative_offset).expect("literal offset fits in u64"),
        )
        .expect("literal descriptor offset is representable");
        program.extend_from_slice(&descriptor.to_le_bytes());
        relative_offset = relative_offset
            .checked_add(literal.len())
            .expect("literal offset fits");
    }
    for literal in literals {
        program.extend_from_slice(literal);
    }
    program.extend(std::iter::repeat_n(0_u8, post_pad));
    program.extend_from_slice(code);
    program
}

#[derive(Clone, Copy)]
enum BoundContractMode {
    AbiMismatch,
    CodeMismatch,
    MissingManifest,
    MissingAbi,
    ZeroAbi,
}

struct BoundContractFixture {
    state: State,
    transaction: SignedTransaction,
    code_hash: Hash,
    abi_hash: Hash,
    bound_hash: Hash,
    manifest_abi_hash: Option<Hash>,
}

fn bound_contract_fixture(mode: BoundContractMode) -> BoundContractFixture {
    let (program, header_len, metadata) = sample_program();
    let (code_hash, abi_hash) = super::compute_program_hashes(&metadata, header_len, &program);
    let contract_address: ContractAddress =
        "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
            .parse()
            .expect("contract address");
    let key_pair = checked_keypair();
    let authority = AccountId::new(key_pair.public_key().clone());
    let bound_hash = if matches!(mode, BoundContractMode::CodeMismatch) {
        Hash::new(b"other-binding")
    } else {
        code_hash
    };
    let manifest_abi_hash = match mode {
        BoundContractMode::AbiMismatch => {
            let mut bytes = [0u8; 32];
            bytes.copy_from_slice(abi_hash.as_ref());
            bytes[0] ^= 0xFF;
            Some(Hash::prehashed(bytes))
        }
        BoundContractMode::CodeMismatch => Some(abi_hash),
        BoundContractMode::MissingManifest | BoundContractMode::MissingAbi => None,
        BoundContractMode::ZeroAbi => Some(Hash::prehashed([0; 32])),
    };

    let mut world = crate::state::World::default();
    world
        .contract_instances
        .insert(contract_address.clone(), bound_hash);
    if !matches!(mode, BoundContractMode::MissingManifest) {
        world.contract_manifests.insert(
            code_hash,
            iroha_data_model::smart_contract::manifest::ContractManifest {
                seiyaku_name: None,
                code_hash: Some(code_hash),
                abi_hash: manifest_abi_hash,
                compiler_fingerprint: None,
                features_bitmap: None,
                access_set_hints: None,
                entrypoints: None,
                states: None,
                kotoba: None,
                error_codes: None,
                provenance: None,
            }
            .signed(&key_pair),
        );
    }
    let state = State::new_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    let mut transaction_metadata = Metadata::default();
    transaction_metadata.insert(
        Name::from_str("contract_address").expect("static name"),
        Json::new(contract_address.to_string()),
    );
    let transaction =
        TransactionBuilder::new(state.chain_id.clone(), authority, test_fee_payment())
            .with_metadata(transaction_metadata)
            .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
            .sign(key_pair.private_key());

    BoundContractFixture {
        state,
        transaction,
        code_hash,
        abi_hash,
        bound_hash,
        manifest_abi_hash,
    }
}

fn pre_execution_transaction(program: Vec<u8>) -> (State, SignedTransaction) {
    let key_pair = checked_keypair();
    let authority = AccountId::new(key_pair.public_key().clone());
    let domain = iroha_data_model::domain::Domain::new(
        DomainId::try_new("wonderland", "universal").expect("valid domain"),
    )
    .build(&authority);
    let account = build_wonderland_account(&authority);
    let state = State::new_with_chain(
        crate::state::World::with([domain], [account], []),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        ChainId::from("chain"),
    );
    let transaction =
        TransactionBuilder::new(state.chain_id.clone(), authority, test_fee_payment())
            .with_metadata(Metadata::default())
            .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
            .sign(key_pair.private_key());
    (state, transaction)
}

#[test]
fn overlay_rejects_manifest_abi_mismatch_before_execution() {
    let fixture = bound_contract_fixture(BoundContractMode::AbiMismatch);
    let expected = fixture.manifest_abi_hash.unwrap();
    let res = build_overlay_for_transaction(&fixture.transaction, &fixture.state.view());
    assert!(matches!(
        res,
        Err(OverlayBuildError::HeaderPolicy(
            IvmAdmissionError::ManifestAbiHashMismatch(info)
        )) if info.expected == expected && info.actual == fixture.abi_hash
    ));
}

#[test]
fn raw_and_proved_ivm_reject_spoofed_contract_alias_metadata() {
    use iroha_data_model::{
        metadata::Metadata,
        prelude::{AccountId, IvmBytecode, TransactionBuilder},
        transaction::IvmProved,
    };
    use iroha_primitives::json::Json;
    use std::sync::Arc;

    let compiler =
        ivm::KotodamaCompiler::new_with_options(ivm::kotodama::compiler::CompilerOptions {
            force_zk: true,
            max_cycles: 10_000,
            ..ivm::kotodama::compiler::CompilerOptions::default()
        });
    let (program, manifest) = compiler
        .compile_source_with_manifest(
            r#"
seiyaku AliasBoundArguments {
  kotoage fn main(int value) authorize("CanInvokeOverlayFixture") {
    let _value = value;
  }
}
"#,
        )
        .expect("compile parameterized ZK alias-binding fixture");
    let parsed = ivm::ProgramMetadata::parse(&program).expect("parse parameterized alias fixture");
    let header_len = parsed.header_len;
    let meta = parsed.metadata;
    let (code_hash, abi_hash) = super::compute_program_hashes(&meta, header_len, &program);
    let bytecode = IvmBytecode::from_compiled(program);
    let kp = checked_keypair();
    let authority = AccountId::new(kp.public_key().clone());
    let contract_address = ContractAddress::derive(
        0,
        &authority,
        9,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let active_alias: iroha_data_model::smart_contract::ContractAlias =
        "router::universal".parse().expect("active alias");
    let spoofed_alias = "benefit::universal";

    let domain = iroha_data_model::domain::Domain::new(
        DomainId::try_new("wonderland", "universal").expect("valid domain"),
    )
    .build(&authority);
    let account = build_wonderland_account(&authority);
    let mut world = crate::state::World::with([domain], [account], []);
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    world
        .contract_code
        .insert(code_hash, bytecode.as_ref().to_vec());
    assert_eq!(manifest.abi_hash, Some(abi_hash));
    world.contract_manifests.insert(code_hash, manifest);
    world
        .bind_contract_alias(&contract_address, active_alias.clone(), None, None, 0)
        .expect("bind canonical alias");
    let mut permissions = iroha_data_model::permission::Permissions::new();
    assert!(
        permissions.insert(iroha_data_model::permission::Permission::new(
            "CanInvokeOverlayFixture".to_owned(),
            Json::new(()),
        ))
    );
    world
        .account_permissions_mut_for_testing()
        .insert(authority.clone(), permissions);
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let mut state = crate::state::State::new_for_testing(world, Arc::clone(&kura), query);
    state.zk.halo2.enabled = true;
    let summary = IvmCache::new()
        .summarize_program(bytecode.as_ref())
        .expect("program summary");

    let assert_spoofed_alias_denied_without_decode = |label: &str, executable: Executable| {
        let mut metadata = Metadata::default();
        metadata.insert(
            "contract_address".parse().expect("metadata key"),
            Json::new(contract_address.to_string()),
        );
        metadata.insert(
            "contract_alias".parse().expect("metadata key"),
            Json::new(spoofed_alias),
        );
        metadata.insert(
            "contract_entrypoint".parse().expect("metadata key"),
            Json::new("main"),
        );
        metadata.insert(
            "contract_payload".parse().expect("metadata key"),
            Json::from(norito::json!({ "value": "7" })),
        );
        let tx = TransactionBuilder::new(
            state.chain_id.clone(),
            authority.clone(),
            test_fee_payment(),
        )
        .with_metadata(metadata)
        .with_executable(executable)
        .sign(kp.private_key());
        ivm::reset_argument_record_decode_count();
        let error = build_overlay_for_transaction(&tx, &state.view())
            .expect_err("spoofed alias must fail before VM/proof execution");
        assert!(
            matches!(
                error,
                OverlayBuildError::ContractCall(ref message)
                    if message.contains("contract alias")
                        && message.contains(spoofed_alias)
                        && message.contains("is not bound in live state")
            ),
            "unexpected {label} spoofed-alias error: {error:?}"
        );
        assert_eq!(
            ivm::argument_record_decode_count(),
            0,
            "{label} spoofed-alias denial must precede argument decoding"
        );

        let mut canonical_metadata = Metadata::default();
        canonical_metadata.insert(
            "contract_address".parse().expect("metadata key"),
            Json::new(contract_address.to_string()),
        );
        canonical_metadata.insert(
            "contract_alias".parse().expect("metadata key"),
            Json::new(active_alias.to_string()),
        );
        canonical_metadata.insert(
            "contract_entrypoint".parse().expect("metadata key"),
            Json::new("main"),
        );
        canonical_metadata.insert(
            "contract_payload".parse().expect("metadata key"),
            Json::from(norito::json!({ "value": "7" })),
        );
        let canonical_tx = TransactionBuilder::new(
            state.chain_id.clone(),
            authority.clone(),
            test_fee_payment(),
        )
        .with_metadata(canonical_metadata)
        .with_executable(tx.instructions().clone())
        .sign(kp.private_key());
        ivm::reset_argument_record_decode_count();
        validate_contract_binding(&state.view(), &canonical_tx, &summary)
            .expect("canonical alias must satisfy the live binding");
        authorize_and_prepare_raw_contract_dispatch(
            &state.view(),
            &canonical_tx,
            &summary,
            TEST_GAS_LIMIT,
        )
        .expect("canonical alias control must reach argument preparation");
        assert_eq!(
            ivm::argument_record_decode_count(),
            1,
            "{label} canonical-alias control must prove the decoder is reachable"
        );
    };
    assert_spoofed_alias_denied_without_decode("raw IVM", Executable::Ivm(bytecode.clone()));
    assert_spoofed_alias_denied_without_decode(
        "proved IVM",
        Executable::IvmProved(IvmProved {
            bytecode,
            overlay: Vec::<InstructionBox>::new().into(),
            events_commitment: Hash::new(b"events"),
            gas_policy_commitment: Hash::new(b"gas"),
        }),
    );
}

#[test]
fn raw_and_proved_ivm_reject_header_substitution_for_bound_contract() {
    use iroha_data_model::{
        metadata::Metadata,
        prelude::{AccountId, IvmBytecode, TransactionBuilder},
        transaction::IvmProved,
    };
    use iroha_primitives::json::Json;
    use std::sync::Arc;

    let (stored_program, header_len, meta) = sample_program_zk_mode();
    let (code_hash, abi_hash) = super::compute_program_hashes(&meta, header_len, &stored_program);
    let stored_bytecode = IvmBytecode::from_compiled(stored_program.clone());
    let mut substituted_program = stored_program;
    substituted_program[8] ^= 0x01;
    let substituted_bytecode = IvmBytecode::from_compiled(substituted_program);
    let substituted_summary = IvmCache::new()
        .summarize_program(substituted_bytecode.as_ref())
        .expect("substituted program summary");
    assert_ne!(
        substituted_summary.code_hash, code_hash,
        "the canonical contract hash must authenticate the execution header"
    );
    assert_ne!(
        substituted_bytecode.as_ref(),
        stored_bytecode.as_ref(),
        "the negative control must alter the excluded IVM header"
    );

    let kp = checked_keypair();
    let authority = AccountId::new(kp.public_key().clone());
    let contract_address = ContractAddress::derive(
        0,
        &authority,
        10,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let mut world = crate::state::World::default();
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    world
        .contract_code
        .insert(code_hash, stored_bytecode.as_ref().to_vec());
    world.contract_manifests.insert(
        code_hash,
        ContractManifest {
            seiyaku_name: None,
            code_hash: Some(code_hash),
            abi_hash: Some(abi_hash),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_codes: None,
            provenance: None,
        }
        .signed(&kp),
    );
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let state = crate::state::State::new_for_testing(world, Arc::clone(&kura), query);

    let executable_variants = [
        Executable::Ivm(substituted_bytecode.clone()),
        Executable::IvmProved(IvmProved {
            bytecode: substituted_bytecode,
            overlay: Vec::<InstructionBox>::new().into(),
            events_commitment: Hash::new(b"events"),
            gas_policy_commitment: Hash::new(b"gas"),
        }),
    ];
    for executable in executable_variants {
        let mut metadata = Metadata::default();
        metadata.insert(
            "contract_address".parse().expect("metadata key"),
            Json::new(contract_address.to_string()),
        );
        let tx = TransactionBuilder::new(
            state.chain_id.clone(),
            authority.clone(),
            test_fee_payment(),
        )
        .with_metadata(metadata)
        .with_executable(executable)
        .sign(kp.private_key());
        let error = validate_contract_binding(&state.view(), &tx, &substituted_summary)
            .expect_err("header-substituted artifact must fail before VM/proof execution");
        assert!(
            matches!(
                error,
                OverlayBuildError::ContractCall(ref message)
                    if message.contains("is bound to code")
                        && message.contains("not executing code")
            ),
            "unexpected bytecode-binding error: {error:?}"
        );
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn overlay_rejects_axt_without_policy_entries() {
    use iroha_data_model::{
        nexus::{AxtRejectReason, DataSpaceId, LaneId},
        prelude::{AccountId, IvmBytecode, TransactionBuilder},
        transaction::Executable,
    };
    use ivm::{
        axt::{self, AssetHandle, GroupBinding, HandleBudget, HandleSubject, RemoteSpendIntent},
        encoding, instruction,
        pointer_abi::PointerType,
        syscalls as ivm_sys,
    };
    use std::sync::Arc;

    let dsid = DataSpaceId::new(7);
    let descriptor = axt::AxtDescriptor {
        dsids: vec![dsid],
        touches: Vec::new(),
    };
    let binding = axt::compute_binding(&descriptor).expect("binding");
    let kp = checked_keypair();
    let authority = AccountId::new(kp.public_key().clone());
    let authority_str = authority.to_string();
    let handle = AssetHandle {
        scope: vec!["transfer".into()],
        subject: HandleSubject {
            account: authority_str.clone(),
            origin_dsid: Some(dsid),
        },
        budget: HandleBudget {
            remaining: "10".parse().expect("canonical handle quantity"),
            per_use: Some("10".parse().expect("canonical handle quantity")),
        },
        handle_era: 1,
        sub_nonce: 1,
        group_binding: GroupBinding {
            composability_group_id: vec![0xAA; 32],
            epoch_id: 1,
        },
        target_lane: LaneId::new(1),
        axt_binding: binding.to_vec(),
        manifest_view_root: vec![0x11; 32],
        expiry_slot: 40,
        max_clock_skew_ms: Some(0),
    };
    let intent = RemoteSpendIntent {
        asset_dsid: dsid,
        op: axt::SpendOp {
            kind: "transfer".into(),
            from: authority_str,
            to: "sorauﾛ1NfｷgﾉﾓﾉBｦKﾌﾘﾒoﾇﾂﾛrG81ﾋjWﾎﾕVncwﾌSｱ3pﾘﾋﾉhUS9Q76".into(),
            amount: Some("5".parse().expect("canonical spend quantity")),
        },
    };

    let descriptor_tlv = make_tlv(PointerType::AxtDescriptor as u16, &norito_blob(&descriptor));
    let dsid_tlv = make_tlv(PointerType::DataSpaceId as u16, &norito_blob(&dsid));
    let handle_tlv = make_tlv(PointerType::AssetHandle as u16, &norito_blob(&handle));
    let intent_tlv = make_tlv(PointerType::NoritoBytes as u16, &norito_blob(&intent));

    let literals = [descriptor_tlv, dsid_tlv, handle_tlv, intent_tlv];

    let mut code = Vec::new();
    let mut emit = |word: u32| code.extend_from_slice(&word.to_le_bytes());
    for (index, register) in [40_u8, 41, 42, 43].into_iter().enumerate() {
        emit(encoding::wide::encode_literal(
            instruction::wide::memory::LDLIT,
            10,
            u16::try_from(index).expect("literal index fits in u16"),
        ));
        emit(encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            u8::try_from(ivm_sys::SYSCALL_INPUT_PUBLISH_TLV).expect("syscall fits in u8"),
        ));
        emit(encoding::wide::encode_rr(
            instruction::wide::arithmetic::ADD,
            register,
            10,
            0,
        ));
    }
    emit(encoding::wide::encode_rr(
        instruction::wide::arithmetic::ADD,
        10,
        40,
        0,
    ));
    emit(encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(ivm_sys::SYSCALL_AXT_BEGIN).expect("syscall fits in u8"),
    ));
    emit(encoding::wide::encode_rr(
        instruction::wide::arithmetic::ADD,
        10,
        41,
        0,
    ));
    emit(encoding::wide::encode_rr(
        instruction::wide::arithmetic::ADD,
        11,
        0,
        0,
    ));
    emit(encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(ivm_sys::SYSCALL_AXT_TOUCH).expect("syscall fits in u8"),
    ));
    emit(encoding::wide::encode_rr(
        instruction::wide::arithmetic::ADD,
        10,
        42,
        0,
    ));
    emit(encoding::wide::encode_rr(
        instruction::wide::arithmetic::ADD,
        11,
        43,
        0,
    ));
    emit(encoding::wide::encode_rr(
        instruction::wide::arithmetic::ADD,
        12,
        0,
        0,
    ));
    emit(encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(ivm_sys::SYSCALL_USE_ASSET_HANDLE).expect("syscall fits in u8"),
    ));
    emit(encoding::wide::encode_halt());

    let program = program_with_literals(&code, &literals);
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let state = crate::state::State::new_for_testing(
        crate::state::World::default(),
        Arc::clone(&kura),
        query,
    );
    assert!(
        state.view().axt_policy_snapshot().entries.is_empty(),
        "expected empty AXT policy snapshot"
    );

    let metadata = iroha_data_model::metadata::Metadata::default();
    let tx = TransactionBuilder::new(state.chain_id.clone(), authority, test_fee_payment())
        .with_metadata(metadata)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
        .sign(kp.private_key());

    let err = build_overlay_for_transaction(&tx, &state.view())
        .expect_err("overlay should reject AXT handle without policy entry");
    match err {
        OverlayBuildError::AxtReject(ctx) => {
            assert_eq!(ctx.reason, AxtRejectReason::MissingPolicy);
            assert_eq!(ctx.dataspace, Some(dsid));
            assert_eq!(ctx.lane, Some(LaneId::new(1)));
        }
        other => panic!("expected AxtReject, got {other:?}"),
    }
}

#[test]
fn overlay_rejects_contract_binding_code_hash_mismatch() {
    let fixture = bound_contract_fixture(BoundContractMode::CodeMismatch);
    let res = build_overlay_for_transaction(&fixture.transaction, &fixture.state.view());
    assert!(
        matches!(
            res,
            Err(OverlayBuildError::ContractCall(ref message))
                if message.contains(&fixture.bound_hash.to_string())
                    && message.contains(&fixture.code_hash.to_string())
                    && message.contains("is bound to code")
        ),
        "the live contract identity must reject the mismatched binding first: {res:?}"
    );
}

#[test]
fn overlay_requires_manifest_for_bound_instance() {
    let fixture = bound_contract_fixture(BoundContractMode::MissingManifest);
    let res = build_overlay_for_transaction(&fixture.transaction, &fixture.state.view());
    assert!(matches!(
        res,
        Err(OverlayBuildError::HeaderPolicy(
            IvmAdmissionError::BytecodeDecodingFailed(msg)
        )) if msg.contains("manifest missing")
    ));
}

#[test]
fn overlay_requires_manifest_abi_for_bound_instance() {
    let fixture = bound_contract_fixture(BoundContractMode::MissingAbi);
    let res = build_overlay_for_transaction(&fixture.transaction, &fixture.state.view());
    assert!(matches!(
        res,
        Err(OverlayBuildError::HeaderPolicy(
            IvmAdmissionError::ManifestAbiHashMissing
        ))
    ));

    // Ensure ABI mismatch still reports the structured error when abi_hash is present.
    let fixture = bound_contract_fixture(BoundContractMode::ZeroAbi);
    let res = build_overlay_for_transaction(&fixture.transaction, &fixture.state.view());
    assert!(matches!(
        res,
        Err(OverlayBuildError::HeaderPolicy(
            IvmAdmissionError::ManifestAbiHashMismatch(_)
        ))
    ));
}

#[test]
fn pre_execution_policy_allows_scallx_opcode() {
    let meta = ivm::ProgramMetadata {
        max_cycles: 8,
        ..ivm::ProgramMetadata::default()
    };
    let mut program = meta.encode();
    program.extend_from_slice(
        &ivm::encoding::wide::encode_syscallx(ivm::syscalls::SYSCALL_DEBUG_PRINT).to_le_bytes(),
    );
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());

    let (state, transaction) = pre_execution_transaction(program);
    let res = build_overlay_for_transaction(&transaction, &state.view());
    assert!(res.is_ok(), "SCALLX is part of the first-release ABI");
}

#[test]
fn pre_execution_policy_ignores_literal_table() {
    // Authenticated pointer literal with a 0x62 payload byte to ensure
    // pre-execution opcode scans skip the complete literal section.
    let literal = make_tlv(
        ivm::pointer_abi::PointerType::NoritoBytes as u16,
        &norito_blob(&vec![0x62_u8]),
    );
    let program = program_with_literals(
        &ivm::encoding::wide::encode_halt().to_le_bytes(),
        &[literal],
    );

    let (state, transaction) = pre_execution_transaction(program);
    let res = build_overlay_for_transaction(&transaction, &state.view());
    assert!(res.is_ok(), "literal table should not affect opcode scan");
}

#[test]
fn redundant_contract_ops_are_pruned() {
    use std::sync::Arc;

    use iroha_data_model::smart_contract::manifest::ContractManifest;

    use crate::{kura::Kura, query::store::LiveQueryStore, state::State};

    let (program, header_len, meta) = sample_program();
    let (code_hash, abi_hash) = super::compute_program_hashes(&meta, header_len, &program);

    let mut world = crate::state::World::default();
    let manifest = ContractManifest {
        seiyaku_name: None,
        code_hash: Some(code_hash),
        abi_hash: Some(abi_hash),
        compiler_fingerprint: None,
        features_bitmap: None,
        access_set_hints: None,
        entrypoints: None,
        states: None,
        kotoba: None,
        error_codes: None,
        provenance: None,
    };
    world.contract_manifests.insert(code_hash, manifest.clone());
    world.contract_code.insert(code_hash, program.clone());
    let contract_address: ContractAddress =
        "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
            .parse()
            .expect("contract address");
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, Arc::clone(&kura), query);

    let mut queued: Vec<InstructionBox> = vec![
        RegisterSmartContractBytes {
            code_hash,
            code: program.clone(),
        }
        .into(),
        RegisterSmartContractCode {
            manifest: manifest.clone(),
        }
        .into(),
        ActivateContractInstance {
            contract_address,
            code_hash,
        }
        .into(),
        RemoveSmartContractBytes {
            code_hash,
            reason: None,
        }
        .into(),
    ];
    prune_redundant_contract_ops(&state.view(), &mut queued);
    assert_eq!(queued.len(), 1);
    assert!(
        queued[0]
            .as_any()
            .downcast_ref::<RemoveSmartContractBytes>()
            .is_some()
    );
}

#[test]
fn sample_smart_contract_overlay_executes() {
    use std::sync::Arc;

    use iroha_data_model::{
        metadata::Metadata, prelude::TransactionBuilder, transaction::Executable,
    };
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

    let chain: ChainId = "chain".parse().expect("valid chain id");
    let metadata = Metadata::default();
    let (program, _, _) = sample_program();
    let tx = TransactionBuilder::new(chain, ALICE_ID.clone(), test_fee_payment())
        .with_metadata(metadata)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
        .sign(ALICE_KEYPAIR.private_key());

    let accounts = vec![ALICE_ID.clone()];
    let bytes: Vec<u8> = match tx.instructions() {
        Executable::Ivm(code) => code.as_ref().to_vec(),
        _ => unreachable!("expected IVM executable"),
    };
    let parsed = ivm::ProgramMetadata::parse(&bytes).expect("metadata parses");
    let decoded =
        ivm::ivm_cache::global_get_with_meta(&bytes[parsed.code_offset..], &parsed.metadata)
            .expect("bytecode decodes before execution");
    let mut vm = ivm::IVM::new(TEST_GAS_LIMIT);
    let host = crate::smartcontracts::ivm::host::CoreHost::with_accounts(
        tx.authority().clone(),
        Arc::new(accounts),
    );
    vm.set_host(host);
    vm.load_program(&bytes).expect("program loads");
    vm.set_gas_limit(TEST_GAS_LIMIT);
    if let Err(err) = vm.run() {
        let code_bytes = vm.memory.read_code_bytes();
        let original_code = bytes[parsed.header_len..].to_vec();
        let diffs = code_bytes
            .iter()
            .zip(original_code.iter())
            .filter(|(a, b)| a != b)
            .count();
        let pc_usize = usize::try_from(vm.pc).ok();
        let word = pc_usize.and_then(|pc| {
            if pc + 4 <= code_bytes.len() {
                let mut buf = [0u8; 4];
                buf.copy_from_slice(&code_bytes[pc..pc + 4]);
                Some(u32::from_le_bytes(buf))
            } else {
                None
            }
        });
        let target_pc = vm.pc.saturating_sub(parsed.prefix_len() as u64);
        let has_decoded = decoded.iter().any(|op| op.pc == target_pc);
        let decoded_inst = decoded
            .iter()
            .find(|op| op.pc == target_pc)
            .map(|op| op.inst);
        let r10 = vm.registers.get(10);
        let r11 = vm.registers.get(11);
        let r12 = vm.registers.get(12);
        let dump_tlv = |addr: u64, vm: &ivm::IVM| -> Option<String> {
            let mut buf = vec![0u8; 48];
            vm.memory
                .load_bytes(addr, &mut buf)
                .ok()
                .map(|()| hex::encode(buf))
        };
        panic!(
            "vm.run failed: {err:?} pc=0x{:x} gas_remaining={} word={word:#?} decoded_entry={has_decoded} inst={decoded_inst:#?} code_diffs={diffs} r10=0x{r10:x} r11=0x{r11:x} r12=0x{r12:x} tlv10={:?} tlv11={:?} tlv12={:?}",
            vm.pc,
            vm.gas_remaining,
            dump_tlv(r10, &vm),
            dump_tlv(r11, &vm),
            dump_tlv(r12, &vm)
        );
    }
}
