use std::collections::{HashMap, HashSet};

use indexmap::IndexSet;
use iroha_data_model::{
    DomainId,
    asset::{AssetBalanceScope, id::AssetDefinitionId},
    smart_contract::manifest::EntrypointDescriptor,
};

use super::{
    ACCOUNT_WILDCARD_KEY, AUTHORITY_ACCOUNT_KEY, AccessHintDiagnostics, AccessSets,
    COLLECTION_ITERATION_CAP, Compiler, CompilerMode, CompilerOptions, DEFAULT_MAX_CYCLES,
    DataKind, DeferredTransfer, GLOBAL_WILDCARD_KEY, HINT_SKIP_CONTRACT_CALL_TARGET,
    HINT_SKIP_DYNAMIC_STATE_PATH, HINT_SKIP_LITERAL_TRIGGER_SPEC_DECODE, HINT_SKIP_OPAQUE_ISI,
    IrAccessClass, LiteralFixups, NFT_COARSE_KEY, STATE_WILDCARD_KEY, TRAMPOLINE_ISLAND_BYTES,
    TransferKind, WIDE_IMM_MAX, checked_align_stack_frame_size, classify_ir_access,
    collect_dynamic_access_hints, decoded_control_target, emit_addi,
    emit_get_private_input_arguments, emit_load64, emit_parallel_register_moves,
    emit_private_numeric_valcom_arguments, emit_store64, encode_addi, encode_jal, encode_nop,
    patch_indexed_literal_load, patch_literal_load, pointer_type_for_kind, push_narrow_syscall,
    push_word, record_isi_access, relax_control_transfers_with_trampolines, reserve_word,
    stack_slot_offset_bytes,
};
use crate::{
    ast::BinaryOp,
    builtins::BuiltinAccess,
    ir,
    parser::parse_test_fragment as parse,
    semantic::{self, analyze},
};
use crate::{
    encoding, instruction,
    metadata::{EmbeddedStateDescriptor, EmbeddedStateType, ProgramMetadata},
    pointer_abi::PointerType,
};
use ivm_abi::{metadata::EmbeddedEntrypointDescriptor, syscalls};

fn test_mode_compiler() -> Compiler {
    Compiler::new_with_options(CompilerOptions {
        mode: CompilerMode::Test,
        ..CompilerOptions::default()
    })
}

fn canonical_norito_hex<T: norito::NoritoSerialize>(value: &T) -> String {
    let bytes =
        ivm_abi::codec::encode_canonical_norito(value).expect("encode canonical test frame");
    format!("0x{}", hex::encode(bytes))
}

fn alternate_norito_hex<T: norito::NoritoSerialize>(value: &T) -> String {
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    let bytes = norito::to_bytes(value).expect("encode alternate-layout test frame");
    format!("0x{}", hex::encode(bytes))
}

fn sample_asset_handle() -> crate::axt::AssetHandle {
    use iroha_data_model::nexus::{DataSpaceId, LaneId};

    use crate::axt::{AssetHandle, GroupBinding, HandleBudget, HandleSubject};

    AssetHandle {
        scope: vec!["transfer".to_owned()],
        subject: HandleSubject {
            account: "subject".to_owned(),
            origin_dsid: Some(DataSpaceId::new(7)),
        },
        budget: HandleBudget {
            remaining: "1".parse().expect("canonical quantity"),
            per_use: None,
        },
        handle_era: 1,
        sub_nonce: 1,
        group_binding: GroupBinding {
            composability_group_id: vec![1],
            epoch_id: 1,
        },
        target_lane: LaneId::new(0),
        axt_binding: vec![1; 32],
        manifest_view_root: vec![2; 32],
        expiry_slot: 1,
        max_clock_skew_ms: None,
    }
}

fn instruction_words(code: &[u8]) -> Vec<u32> {
    code.chunks_exact(4)
        .map(|word| u32::from_le_bytes(word.try_into().expect("instruction word")))
        .collect()
}

fn find_entrypoint<'a>(
    entrypoints: &'a [EntrypointDescriptor],
    name: &str,
) -> &'a EntrypointDescriptor {
    entrypoints
        .iter()
        .find(|entrypoint| entrypoint.name == name)
        .unwrap_or_else(|| panic!("missing {name} entrypoint"))
}

fn assert_access_hints_complete(entrypoint: &EntrypointDescriptor) {
    assert_eq!(entrypoint.access_hints_complete, Some(true));
    assert!(entrypoint.access_hints_skipped.is_empty());
}

fn find_embedded_entrypoint<'a>(
    entrypoints: &'a [EmbeddedEntrypointDescriptor],
    name: &str,
) -> &'a EmbeddedEntrypointDescriptor {
    entrypoints
        .iter()
        .find(|entrypoint| entrypoint.name == name)
        .unwrap_or_else(|| panic!("missing embedded {name} entrypoint"))
}

fn assert_embedded_access_hints_complete(entrypoint: &EmbeddedEntrypointDescriptor) {
    assert_eq!(entrypoint.access_hints_complete, Some(true));
    assert!(entrypoint.access_hints_skipped.is_empty());
}

fn assert_global_access_fallback(entrypoint: &EntrypointDescriptor) {
    assert!(
        entrypoint
            .read_keys
            .iter()
            .any(|key| key == GLOBAL_WILDCARD_KEY)
    );
    assert!(
        entrypoint
            .write_keys
            .iter()
            .any(|key| key == GLOBAL_WILDCARD_KEY)
    );
    assert_eq!(entrypoint.access_hints_complete, Some(false));
}

fn assert_compiled_syscalls_present(
    code: &[u8],
    syscalls: &[(u32, &str)],
    conversion_context: &str,
) {
    for &(syscall, label) in syscalls {
        let needle = encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            u8::try_from(syscall).expect(conversion_context),
        )
        .to_le_bytes();
        assert!(
            code.windows(needle.len()).any(|window| window == needle),
            "expected {label} syscall in compiled code"
        );
    }
}

fn compile_with_injected_ir(instructions: Vec<ir::Instr>) -> Result<Vec<u8>, String> {
    let options = CompilerOptions::default();
    let session = crate::session::CompilerSession::new(options.clone());
    let source_name = "axt_literal_validation.ko";
    let parsed = session
        .parse_compilation_unit(crate::session::CompileRequest {
            source: include_str!("../../test_sources/001_compile_with_injected_ir.ko"),
            source_name: Some(source_name),
        })
        .map_err(|diagnostics| diagnostics.render_human())?;
    let resolved = session
        .resolve_compilation_unit(parsed)
        .map_err(|diagnostics| diagnostics.render_human())?;
    let typed = session
        .type_effect_compilation_unit(resolved)
        .map_err(|diagnostics| diagnostics.render_human())?;
    let compiler = Compiler::new_with_options(options);
    let lowered = compiler
        .lower_typed_program(typed, Some(source_name))
        .map_err(|diagnostics| diagnostics.render_human())?;
    let ssa = compiler
        .construct_ssa_program(lowered)
        .map_err(|diagnostics| diagnostics.render_human())?;
    let optimized = compiler
        .optimize_ssa_program(ssa)
        .map_err(|diagnostics| diagnostics.render_human())?;
    let mut codegen = compiler
        .destroy_ssa_program(optimized)
        .map_err(|diagnostics| diagnostics.render_human())?;
    let function = codegen
        .ir_program
        .functions
        .iter_mut()
        .find(|function| function.name == "run")
        .expect("production entrypoint survives SSA retention");
    function.entry = ir::Label(0);
    function.blocks = vec![ir::BasicBlock {
        label: ir::Label(0),
        instrs: instructions,
        terminator: ir::Terminator::Return(None),
    }];
    compiler
        .compile_codegen(codegen)
        .map(|artifact| artifact.bytes)
}

#[test]
fn callmulti_codegen_enforces_the_v1_return_register_limit() {
    let mut destinations = Vec::new();
    for index in 0..=crate::regalloc::MAX_RETURN_VALUES {
        destinations.push(ir::Temp(index));
    }

    let error = compile_with_injected_ir(vec![ir::Instr::CallMulti {
        callee: "run".to_owned(),
        args: Vec::new(),
        dests: destinations.clone(),
    }])
    .expect_err("CallMulti must reject one more than the V1 return-register limit");
    assert!(error.contains("too many return values in call"), "{error}");

    destinations.pop();
    compile_with_injected_ir(vec![ir::Instr::CallMulti {
        callee: "run".to_owned(),
        args: Vec::new(),
        dests: destinations,
    }])
    .expect("CallMulti must accept the complete V1 return-register set");
}

fn assert_internal_source_names_rejected(names: &[&str]) {
    let mut calls = String::new();
    for name in names {
        calls.push_str("    ");
        calls.push_str(name);
        calls.push_str("();\n");
    }
    let source = format!(
        "seiyaku CompilerFixture {{\n  view fn probe() -> int {{\n{calls}    return 0;\n  }}\n}}"
    );
    let error = test_mode_compiler()
        .compile_source(&source)
        .expect_err("compiler-internal operations must not resolve from source");
    let internal_diagnostics = error.matches("E_INTERNAL_BUILTIN").count();
    let unknown_diagnostics = error.matches("K2002").count();
    assert!(
        internal_diagnostics + unknown_diagnostics >= names.len(),
        "compiler-internal calls were rejected for the wrong reason: {error}"
    );
    for name in names {
        assert!(
            error.contains(name),
            "missing rejection diagnostic for `{name}`: {error}"
        );
    }
}

fn assert_no_global_access_key(keys: &[String]) {
    assert!(
        keys.iter().all(|key| key != GLOBAL_WILDCARD_KEY),
        "access hints unexpectedly require the global wildcard in {keys:?}"
    );
}

fn assert_test_mode_override_read(keys: &[String]) {
    assert_eq!(
        keys,
        [format!("state:{}", ir::TEST_TRIGGER_EVENT_OVERRIDE_KEY)],
        "test-mode entrypoints must disclose their compiler-owned argument-override read"
    );
}

fn assert_conservative_ledger_read(read_keys: &[String], write_keys: &[String]) {
    assert!(
        read_keys.iter().any(|key| key == GLOBAL_WILDCARD_KEY),
        "unresolved ledger reads must carry the global read wildcard: {read_keys:?}"
    );
    assert!(
        write_keys.iter().all(|key| key != GLOBAL_WILDCARD_KEY),
        "read-only host operations must not claim a global write: {write_keys:?}"
    );
}

fn unresolved_world_access(instr: &ir::Instr) -> (AccessSets, IndexSet<String>) {
    let IrAccessClass::Ledger(access) = classify_ir_access(instr) else {
        panic!("expected ledger access for {instr:?}");
    };
    let string_map = HashMap::new();
    let authority_account_temps = HashSet::new();
    let dataref_kind_map = HashMap::new();
    let instruction_literal_access_map = HashMap::new();
    let mut access_set = AccessSets::default();
    let mut diagnostics = AccessHintDiagnostics::default();
    let mut skips = IndexSet::new();
    record_isi_access(
        instr,
        access,
        0,
        &string_map,
        &authority_account_temps,
        &dataref_kind_map,
        &instruction_literal_access_map,
        &mut access_set,
        &mut diagnostics,
        &mut skips,
    );
    (access_set, skips)
}

#[test]
fn narrow_syscall_emission_preserves_the_wide_immediate_encoding() {
    for number in [syscalls::SYSCALL_CREATE_TRIGGER, 0x01_0042] {
        let mut code = Vec::new();
        push_narrow_syscall(&mut code, number);
        assert_eq!(
            code,
            encoding::wide::encode_sys(instruction::wide::system::SCALL, number as u8,)
                .to_le_bytes()
        );
    }
}

#[test]
fn ir_access_classification_is_registry_backed_and_fail_closed() {
    let temp = ir::Temp(0);
    assert_eq!(
        classify_ir_access(&ir::Instr::ResolveAccountAlias {
            dest: temp,
            alias: temp,
        }),
        IrAccessClass::Ledger(BuiltinAccess::LedgerRead)
    );
    for number in [
        syscalls::SYSCALL_ZK_VERIFY_TRANSFER,
        syscalls::SYSCALL_ZK_VERIFY_UNSHIELD,
        syscalls::SYSCALL_ZK_VERIFY_BATCH,
        syscalls::SYSCALL_ZK_VOTE_VERIFY_BALLOT,
        syscalls::SYSCALL_ZK_VOTE_VERIFY_TALLY,
    ] {
        assert_eq!(
            classify_ir_access(&ir::Instr::ZkVerify {
                number,
                payload: temp,
            }),
            IrAccessClass::Ledger(BuiltinAccess::LedgerRead)
        );
    }
    assert_eq!(
        classify_ir_access(&ir::Instr::ZkVerify {
            number: u32::MAX,
            payload: temp,
        }),
        IrAccessClass::Ledger(BuiltinAccess::Dynamic)
    );
    assert_eq!(
        classify_ir_access(&ir::Instr::CreateNftsForAllUsers),
        IrAccessClass::Ledger(BuiltinAccess::LedgerWrite)
    );
    assert_eq!(
        classify_ir_access(&ir::Instr::StateGet {
            dest: temp,
            path: temp,
        }),
        IrAccessClass::State(BuiltinAccess::StateRead)
    );
    assert_eq!(
        classify_ir_access(&ir::Instr::StateSet {
            path: temp,
            value: temp,
        }),
        IrAccessClass::State(BuiltinAccess::StateWrite)
    );
    assert_eq!(
        classify_ir_access(&ir::Instr::CommitOutput),
        IrAccessClass::None
    );
    assert_eq!(
        classify_ir_access(&ir::Instr::GetPrivateInput {
            dest: temp,
            index: temp,
            kind: ivm_abi::private_input::PrivateInputKindV1::Int,
        }),
        IrAccessClass::None
    );
    assert_eq!(
        classify_ir_access(&ir::Instr::PrivateNumericValcom {
            dest: temp,
            value: temp,
            blind: temp,
        }),
        IrAccessClass::None
    );
    assert_eq!(
        classify_ir_access(&ir::Instr::SetExecutionDepth { value: temp }),
        IrAccessClass::None
    );
}

#[test]
fn unresolved_world_ir_uses_read_or_write_appropriate_wildcards() {
    let temp = ir::Temp(0);
    let (access, skips) = unresolved_world_access(&ir::Instr::ResolveAccountAlias {
        dest: temp,
        alias: temp,
    });
    assert_eq!(
        access.reads,
        IndexSet::from([ACCOUNT_WILDCARD_KEY.to_owned()])
    );
    assert!(access.writes.is_empty());
    assert!(skips.is_empty());

    let (access, skips) = unresolved_world_access(&ir::Instr::ZkVerify {
        number: syscalls::SYSCALL_ZK_VERIFY_TRANSFER,
        payload: temp,
    });
    assert_eq!(
        access.reads,
        IndexSet::from([GLOBAL_WILDCARD_KEY.to_owned()])
    );
    assert!(access.writes.is_empty());
    assert_eq!(skips, IndexSet::from([HINT_SKIP_OPAQUE_ISI.to_owned()]));

    let (access, skips) = unresolved_world_access(&ir::Instr::CreateNftsForAllUsers);
    assert_eq!(
        access.reads,
        IndexSet::from([GLOBAL_WILDCARD_KEY.to_owned()])
    );
    assert_eq!(
        access.writes,
        IndexSet::from([GLOBAL_WILDCARD_KEY.to_owned()])
    );
    assert_eq!(skips, IndexSet::from([HINT_SKIP_OPAQUE_ISI.to_owned()]));
}

#[test]
fn dynamic_state_fallback_preserves_registry_read_write_class() {
    let temp = ir::Temp(0);
    let program = ir::Program {
        functions: vec![
            call_graph_function(
                "read",
                vec![ir::Instr::StateGet {
                    dest: temp,
                    path: temp,
                }],
            ),
            call_graph_function(
                "write",
                vec![ir::Instr::StateSet {
                    path: temp,
                    value: temp,
                }],
            ),
        ],
    };
    let mut access_sets = vec![AccessSets::default(); 2];
    let mut diagnostics = AccessHintDiagnostics::default();
    let mut skips = vec![IndexSet::new(); 2];

    super::derive_state_access_hints(
        &program,
        &HashMap::new(),
        &mut access_sets,
        &mut diagnostics,
        &mut skips,
    );

    assert_eq!(
        access_sets[0].reads,
        IndexSet::from([STATE_WILDCARD_KEY.to_owned()])
    );
    assert!(access_sets[0].writes.is_empty());
    assert_eq!(
        access_sets[1].reads,
        IndexSet::from([STATE_WILDCARD_KEY.to_owned()])
    );
    assert_eq!(
        access_sets[1].writes,
        IndexSet::from([STATE_WILDCARD_KEY.to_owned()])
    );
    assert_eq!(diagnostics.state_wildcards, 2);
    assert_eq!(
        skips,
        vec![
            IndexSet::from([HINT_SKIP_DYNAMIC_STATE_PATH.to_owned()]),
            IndexSet::from([HINT_SKIP_DYNAMIC_STATE_PATH.to_owned()]),
        ]
    );
}

fn canonical_numeric_state_key(base: &str, kind: ir::DataRefKind, value: &str) -> String {
    let encoded = super::encode_pointer_tlv_bytes(kind, value)
        .expect("encode canonical pointer-backed numeric state key");
    format!("state:{base}/{}", hex::encode(encoded))
}

fn sample_account_id() -> iroha_data_model::account::AccountId {
    iroha_data_model::account::AccountId::new(
        "ed0120A98BAFB0663CE08D75EBD506FEC38A84E576A7C9B0897693ED4B04FD9EF2D18D"
            .parse()
            .expect("public key"),
    )
}

fn sample_account_literal() -> String {
    sample_account_id().to_string()
}

fn kotodama_escrow_hex(name: &str) -> String {
    let name: iroha_data_model::name::Name = name.parse().expect("valid escrow name");
    let id = iroha_data_model::escrow::EscrowId::from_kotodama_name(&name);
    hex::encode(id.as_hash().as_ref())
}

fn kotodama_bytes_literal(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("\\x{byte:02x}")).collect()
}

fn sample_account_id_alt() -> iroha_data_model::account::AccountId {
    iroha_data_model::account::AccountId::new(
        "ed012059C8A4DA1EBB5380F74ABA51F502714652FDCCE9611FAFB9904E4A3C4D382774"
            .parse()
            .expect("public key"),
    )
}

#[test]
fn pointer_types_cover_all_data_ref_kinds() {
    use super::ir::DataRefKind::*;
    let cases = [
        (Account, PointerType::AccountId),
        (AssetDef, PointerType::AssetDefinitionId),
        (AssetId, PointerType::AssetId),
        (NftId, PointerType::NftId),
        (Name, PointerType::Name),
        (Json, PointerType::Json),
        (Domain, PointerType::DomainId),
        (Blob, PointerType::Blob),
        (NoritoBytes, PointerType::NoritoBytes),
        (DataSpaceId, PointerType::DataSpaceId),
        (AxtDescriptor, PointerType::AxtDescriptor),
        (AssetHandle, PointerType::AssetHandle),
        (ProofBlob, PointerType::ProofBlob),
        (SoracloudRequest, PointerType::SoracloudRequest),
        (SoracloudResponse, PointerType::SoracloudResponse),
        (Int, PointerType::Int),
        (Decimal, PointerType::Decimal),
        (Quantity, PointerType::Quantity),
    ];
    for (kind, expected) in cases {
        let ty = pointer_type_for_kind(kind);
        assert_eq!(
            ty,
            Some(expected),
            "DataRefKind::{kind:?} should map to PointerType::{expected:?}"
        );
    }
}

#[test]
fn axt_descriptor_literal_encoding_enforces_host_invariants() {
    use iroha_data_model::nexus::DataSpaceId;

    use crate::axt::{AxtDescriptor, AxtTouchSpec};

    fn literal(descriptor: &AxtDescriptor) -> String {
        let bytes = norito::to_bytes(descriptor).expect("encode AXT descriptor");
        format!("0x{}", hex::encode(bytes))
    }

    let dsid = DataSpaceId::new(7);
    let other = DataSpaceId::new(11);
    let touch = AxtTouchSpec {
        dsid,
        read: vec!["orders".to_owned()],
        write: vec!["ledger".to_owned()],
    };
    let valid = AxtDescriptor {
        dsids: vec![dsid],
        touches: vec![touch.clone()],
    };
    let valid_literal = literal(&valid);
    assert!(
        super::encode_pointer_tlv_bytes(ir::DataRefKind::AxtDescriptor, &valid_literal).is_some()
    );
    assert_eq!(
        super::decode_axt_descriptor_literal(&valid_literal),
        Some(valid.clone())
    );
    let alternate_literal = {
        let alternate_flags =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        literal(&valid)
    };
    assert_ne!(alternate_literal, valid_literal);
    assert!(
        super::encode_pointer_tlv_bytes(ir::DataRefKind::AxtDescriptor, &alternate_literal)
            .is_none(),
        "the compiler must not normalize an alternate Norito layout"
    );
    assert_eq!(
        super::decode_axt_descriptor_literal(&alternate_literal),
        None
    );

    let invalid = [
        AxtDescriptor {
            dsids: Vec::new(),
            touches: Vec::new(),
        },
        AxtDescriptor {
            dsids: vec![dsid, dsid],
            touches: Vec::new(),
        },
        AxtDescriptor {
            dsids: vec![other],
            touches: vec![touch.clone()],
        },
        AxtDescriptor {
            dsids: vec![dsid],
            touches: vec![touch.clone(), touch],
        },
        AxtDescriptor {
            dsids: vec![other, dsid],
            touches: Vec::new(),
        },
        AxtDescriptor {
            dsids: vec![dsid, other],
            touches: vec![AxtTouchSpec {
                dsid,
                read: vec![String::new()],
                write: Vec::new(),
            }],
        },
    ];
    for descriptor in invalid {
        let raw = literal(&descriptor);
        assert!(
            super::encode_pointer_tlv_bytes(ir::DataRefKind::AxtDescriptor, &raw).is_none(),
            "compiler must reject host-invalid descriptor: {descriptor:?}"
        );
        assert_eq!(
            super::decode_axt_descriptor_literal(&raw),
            None,
            "access-hint decoding must reject host-invalid descriptor: {descriptor:?}"
        );
    }
}

#[test]
fn capability_pointer_encoding_rejects_context_free_faults() {
    use crate::axt::ProofBlob;

    fn literal<T: norito::NoritoSerialize>(value: &T) -> String {
        let bytes = norito::to_bytes(value).expect("encode capability literal");
        format!("0x{}", hex::encode(bytes))
    }

    let valid_handle = sample_asset_handle();
    let valid_handle_literal = literal(&valid_handle);
    assert!(
        super::encode_pointer_tlv_bytes(ir::DataRefKind::AssetHandle, &valid_handle_literal)
            .is_some()
    );
    assert_eq!(
        super::decode_asset_handle_literal(&valid_handle_literal),
        Some(valid_handle.clone())
    );

    let alternate_handle_literal = {
        let alternate_flags =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        literal(&valid_handle)
    };
    assert_ne!(alternate_handle_literal, valid_handle_literal);
    assert!(
        super::encode_pointer_tlv_bytes(ir::DataRefKind::AssetHandle, &alternate_handle_literal)
            .is_none()
    );
    assert_eq!(
        super::decode_asset_handle_literal(&alternate_handle_literal),
        None
    );

    let mut malformed_handle = valid_handle.clone();
    malformed_handle.manifest_view_root.pop();
    let malformed_handle_literal = literal(&malformed_handle);
    assert!(
        super::encode_pointer_tlv_bytes(ir::DataRefKind::AssetHandle, &malformed_handle_literal)
            .is_none()
    );
    assert_eq!(
        super::decode_asset_handle_literal(&malformed_handle_literal),
        None
    );

    let mut unusable_handle = valid_handle.clone();
    unusable_handle.budget.per_use = Some("0".parse().expect("zero quantity"));
    let unusable_handle_literal = literal(&unusable_handle);
    assert!(
        super::encode_pointer_tlv_bytes(ir::DataRefKind::AssetHandle, &unusable_handle_literal)
            .is_none()
    );
    assert_eq!(
        super::decode_asset_handle_literal(&unusable_handle_literal),
        None
    );

    let empty_proof_literal = literal(&ProofBlob {
        payload: Vec::new(),
        expiry_slot: None,
    });
    assert!(
        super::encode_pointer_tlv_bytes(ir::DataRefKind::ProofBlob, &empty_proof_literal).is_none()
    );
}

#[test]
fn instruction_access_hints_reject_alternate_layout_independent_of_ambient_flags() {
    let instruction = iroha_data_model::isi::InstructionBox::from(iroha_data_model::isi::Log::new(
        iroha_data_model::Level::INFO,
        "canonical access hint".to_owned(),
    ));
    let canonical_payload = ivm_abi::codec::encode_canonical_norito(&instruction)
        .expect("encode canonical InstructionBox fixture");
    let canonical_literal = format!("0x{}", hex::encode(&canonical_payload));

    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate_payload = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&instruction).expect("encode alternate-layout InstructionBox fixture")
    };
    assert_ne!(alternate_payload, canonical_payload);
    assert!(
        norito::decode_from_bytes::<iroha_data_model::isi::InstructionBox>(&alternate_payload)
            .is_ok(),
        "ordinary Norito must accept its advertised alternate layout"
    );
    let alternate_literal = format!("0x{}", hex::encode(alternate_payload));

    let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    assert!(super::decode_instruction_box_literal(&canonical_literal).is_some());
    assert!(super::access_for_instruction_literal(&canonical_literal).is_some());
    assert!(super::decode_instruction_box_literal(&alternate_literal).is_none());
    assert!(super::access_for_instruction_literal(&alternate_literal).is_none());
}

#[test]
fn instruction_access_hints_do_not_unwrap_prewrapped_norito_tlvs() {
    let instruction = iroha_data_model::isi::InstructionBox::from(iroha_data_model::isi::Log::new(
        iroha_data_model::Level::INFO,
        "prewrapped access hint".to_owned(),
    ));
    let instruction_literal = canonical_norito_hex(&instruction);
    let prewrapped =
        super::encode_pointer_tlv_bytes(ir::DataRefKind::NoritoBytes, &instruction_literal)
            .expect("wrap the canonical instruction as a source-level NoritoBytes TLV");
    let prewrapped_literal = format!("0x{}", hex::encode(&prewrapped));

    let emitted =
        super::encode_pointer_tlv_bytes(ir::DataRefKind::NoritoBytes, &prewrapped_literal)
            .expect("emit the literal's exact bytes in the outer pointer TLV");
    let emitted_tlv =
        crate::pointer_abi::validate_tlv_bytes(&emitted).expect("validate emitted pointer TLV");
    assert_eq!(emitted_tlv.payload, prewrapped.as_slice());
    assert_eq!(
        super::decode_norito_literal_payload(&prewrapped_literal),
        Some(prewrapped)
    );
    assert!(super::decode_instruction_box_literal(&prewrapped_literal).is_none());
    assert!(super::access_for_instruction_literal(&prewrapped_literal).is_none());
}

#[test]
fn instruction_access_hints_reject_direct_concrete_instruction_frames() {
    use iroha_data_model::{
        isi::{InstructionBox, zk::SubmitBallot},
        proof::{ProofAttachment, ProofBox, VerifyingKeyId},
    };

    let backend = "halo2/ipa".to_owned();
    let submit = SubmitBallot {
        election_id: "election".to_owned(),
        ciphertext: vec![1, 2, 3],
        ballot_proof: ProofAttachment::new_ref(
            backend.clone(),
            ProofBox::new(backend.clone(), vec![4, 5, 6]),
            VerifyingKeyId::new(backend, "ballot_vk"),
        ),
        nullifier: [7; 32],
    };
    let direct_literal = canonical_norito_hex(&submit);
    assert!(super::decode_instruction_box_literal(&direct_literal).is_none());
    assert!(super::access_for_instruction_literal(&direct_literal).is_none());

    let boxed_literal = canonical_norito_hex(&InstructionBox::from(submit));
    assert!(super::decode_instruction_box_literal(&boxed_literal).is_some());
    assert!(super::access_for_instruction_literal(&boxed_literal).is_some());
}

#[test]
fn codegen_rejects_noncanonical_or_invalid_literal_axt_touch_manifests() {
    use crate::axt::TouchManifest;

    let invalid = TouchManifest {
        read: vec!["z".to_owned(), "a".to_owned()],
        write: Vec::new(),
    };
    let valid = TouchManifest {
        read: vec!["orders".to_owned()],
        write: vec!["ledger".to_owned()],
    };
    let alternate = alternate_norito_hex(&valid);
    assert_ne!(alternate, canonical_norito_hex(&valid));

    for manifest in [canonical_norito_hex(&invalid), alternate] {
        let error = compile_with_injected_ir(vec![
            ir::Instr::DataRef {
                dest: ir::Temp(0),
                kind: ir::DataRefKind::DataSpaceId,
                value: "7".to_owned(),
            },
            ir::Instr::DataRef {
                dest: ir::Temp(1),
                kind: ir::DataRefKind::NoritoBytes,
                value: manifest,
            },
            ir::Instr::AxtTouch {
                dsid: ir::Temp(0),
                manifest: Some(ir::Temp(1)),
            },
        ])
        .expect_err("literal AXT touch manifests must fail closed during full codegen");
        assert!(
            error.contains("invalid AXT touch manifest literal")
                && error.contains("canonical, context-valid TouchManifest frame"),
            "unexpected compiler error: {error}"
        );
    }
}

#[test]
fn codegen_rejects_noncanonical_or_invalid_literal_remote_spend_intents() {
    use iroha_data_model::nexus::DataSpaceId;

    use crate::axt::{RemoteSpendIntent, SpendOp};

    let invalid = RemoteSpendIntent {
        asset_dsid: DataSpaceId::new(7),
        op: SpendOp {
            kind: String::new(),
            from: "from".to_owned(),
            to: "to".to_owned(),
            amount: Some("1".parse().expect("canonical quantity")),
        },
    };
    let valid = RemoteSpendIntent {
        asset_dsid: DataSpaceId::new(7),
        op: SpendOp {
            kind: "transfer".to_owned(),
            from: "from".to_owned(),
            to: "to".to_owned(),
            amount: Some("1".parse().expect("canonical quantity")),
        },
    };
    let alternate = alternate_norito_hex(&valid);
    assert_ne!(alternate, canonical_norito_hex(&valid));
    let handle = canonical_norito_hex(&sample_asset_handle());

    for intent in [canonical_norito_hex(&invalid), alternate] {
        let error = compile_with_injected_ir(vec![
            ir::Instr::DataRef {
                dest: ir::Temp(0),
                kind: ir::DataRefKind::AssetHandle,
                value: handle.clone(),
            },
            ir::Instr::DataRef {
                dest: ir::Temp(1),
                kind: ir::DataRefKind::NoritoBytes,
                value: intent,
            },
            ir::Instr::UseAssetHandle {
                handle: ir::Temp(0),
                intent: ir::Temp(1),
                proof: None,
            },
        ])
        .expect_err("literal remote spend intents must fail closed during full codegen");
        assert!(
            error.contains("invalid AXT remote spend intent literal")
                && error.contains("canonical, context-valid RemoteSpendIntent frame"),
            "unexpected compiler error: {error}"
        );
    }
}

#[test]
fn shared_host_requests_drive_canonical_roots_tally_and_vrf_access_hints() {
    use ivm_abi::host_payload::{RootsGetRequest, VoteGetTallyRequest, VrfEpochSeedRequest};

    let asset: AssetDefinitionId = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"
        .parse()
        .expect("canonical asset definition");
    let roots = RootsGetRequest {
        asset_id: asset.to_string(),
        max: 8,
    };
    let tally = VoteGetTallyRequest {
        election_id: "election".to_owned(),
    };
    let vrf = VrfEpochSeedRequest {
        epoch: 42,
        fallback_to_latest: true,
    };

    let mut roots_access = AccessSets::default();
    assert_eq!(
        super::record_zk_roots_get_access(&canonical_norito_hex(&roots), &mut roots_access),
        Some(())
    );
    assert_eq!(
        roots_access.reads,
        IndexSet::from([super::key_zk_asset(&asset)])
    );
    assert!(roots_access.writes.is_empty());

    let mut tally_access = AccessSets::default();
    assert_eq!(
        super::record_zk_vote_get_tally_access(&canonical_norito_hex(&tally), &mut tally_access),
        Some(())
    );
    assert_eq!(
        tally_access.reads,
        IndexSet::from(["zk:election:election:tally".to_owned()])
    );
    assert!(tally_access.writes.is_empty());

    let mut vrf_access = AccessSets::default();
    assert_eq!(
        super::record_vrf_epoch_seed_access(&canonical_norito_hex(&vrf), &mut vrf_access),
        Some(())
    );
    assert_eq!(
        vrf_access.reads,
        IndexSet::from([
            "vrf:epoch_seed:42".to_owned(),
            "vrf:epoch_seed:latest".to_owned(),
        ])
    );
    assert!(vrf_access.writes.is_empty());

    let alternate_roots = alternate_norito_hex(&roots);
    let alternate_tally = alternate_norito_hex(&tally);
    let alternate_vrf = alternate_norito_hex(&vrf);
    assert_ne!(alternate_roots, canonical_norito_hex(&roots));
    assert_ne!(alternate_tally, canonical_norito_hex(&tally));
    assert_ne!(alternate_vrf, canonical_norito_hex(&vrf));

    for (raw, decode) in [
        (
            alternate_roots,
            super::record_zk_roots_get_access as fn(&str, &mut AccessSets) -> Option<()>,
        ),
        (
            canonical_norito_hex(&tally),
            super::record_zk_roots_get_access,
        ),
        (alternate_tally, super::record_zk_vote_get_tally_access),
        (
            canonical_norito_hex(&roots),
            super::record_zk_vote_get_tally_access,
        ),
        (alternate_vrf, super::record_vrf_epoch_seed_access),
        (
            canonical_norito_hex(&tally),
            super::record_vrf_epoch_seed_access,
        ),
    ] {
        let mut access = AccessSets::default();
        assert_eq!(decode(&raw, &mut access), None);
        assert!(access.reads.is_empty() && access.writes.is_empty());
    }

    let mut malformed_bool =
        ivm_abi::codec::encode_canonical_norito(&vrf).expect("encode canonical VRF request");
    assert_eq!(
        malformed_bool.last(),
        Some(&1),
        "the fixture's final bare field is the true boolean"
    );
    *malformed_bool
        .last_mut()
        .expect("canonical VRF request has a bool field") = 2;
    let mut access = AccessSets::default();
    assert_eq!(
        super::record_vrf_epoch_seed_access(
            &format!("0x{}", hex::encode(malformed_bool)),
            &mut access,
        ),
        None
    );
    assert!(access.reads.is_empty() && access.writes.is_empty());
}

#[test]
fn default_max_cycles_matches_pipeline_bound() {
    let opts = CompilerOptions::default();
    assert_eq!(opts.max_cycles, DEFAULT_MAX_CYCLES);
    assert!(opts.max_cycles > 0);
}

#[test]
fn expression_and_named_call_sugar_emit_identical_executable_bytecode() {
    fn executable_code(source: &str) -> Vec<u8> {
        let artifact = Compiler::new()
            .compile_source(source)
            .expect("compile V1 source");
        let metadata = ProgramMetadata::parse(&artifact).expect("parse V1 artifact");
        artifact[metadata.code_offset..].to_vec()
    }

    let tail = executable_code("seiyaku Equivalence { view fn main(int value) -> int { value } }");
    let explicit =
        executable_code("seiyaku Equivalence { view fn main(int value) -> int { return value; } }");
    assert_eq!(
        tail, explicit,
        "function tail expressions must add no emitted instructions"
    );

    let positional = executable_code(
        "seiyaku Equivalence { fn choose(int count, bool enabled) -> int { if enabled { count } else { 0 } } view fn main() -> int { choose(7, true) } }",
    );
    let named = executable_code(
        "seiyaku Equivalence { fn choose(int count, bool enabled) -> int { if enabled { count } else { 0 } } view fn main() -> int { choose(count: 7, enabled: true) } }",
    );
    assert_eq!(
        named, positional,
        "named-call sugar must be erased before executable code generation"
    );
}

#[test]
fn source_metadata_changes_sidecars_but_not_optimized_ir_or_artifact_bytes() {
    let source_text = "seiyaku MetadataFree { view fn answer(int value) -> int { value + 1 } }";
    let source = crate::source::SourceFile::new(
        crate::source::SourceId(73),
        "contracts/metadata_free.ko",
        source_text,
    );
    let (parsed, _) =
        crate::parser::parse_source_spanned(&source, crate::source::FrontendBudget::v1())
            .expect("parse source-backed program");
    let resolved = crate::resolved::resolve(parsed, &source).expect("resolve source program");
    let sourced = semantic::SemanticContext::new()
        .analyze_resolved(&resolved)
        .expect("analyze source-backed program");
    let mut stripped = sourced.clone();
    stripped.source_files.clear();
    for item in &mut stripped.items {
        let semantic::TypedItem::Function(function) = item;
        function.source = None;
        function.name_source = None;
    }
    for state in &mut stripped.states {
        state.source = None;
    }

    let mut sourced_ir = ir::lower(&sourced).expect("lower source-backed HIR");
    let mut stripped_ir = ir::lower(&stripped).expect("lower metadata-free HIR");
    crate::regalloc::optimize_program(&mut sourced_ir);
    crate::regalloc::optimize_program(&mut stripped_ir);
    assert_eq!(
        sourced_ir, stripped_ir,
        "source metadata must not enter optimized semantic IR"
    );

    let compiler = Compiler::new();
    let sourced_output = compiler
        .compile_typed_program_with_manifest_and_report_diagnostics(sourced, None)
        .expect("compile source-backed HIR");
    let stripped_output = compiler
        .compile_typed_program_with_manifest_and_report_diagnostics(stripped, None)
        .expect("compile metadata-free HIR");
    assert_eq!(sourced_output.artifact, stripped_output.artifact);
    assert_eq!(sourced_output.manifest, stripped_output.manifest);
    assert_eq!(
        sourced_output.contract_interface,
        stripped_output.contract_interface
    );
    assert_eq!(
        sourced_output.report.artifact_hash,
        stripped_output.report.artifact_hash
    );
    assert!(sourced_output.report.source_map.iter().all(|entry| {
        entry.source.source_id == 73
            && entry.source.source_path.as_deref() == Some("contracts/metadata_free.ko")
    }));
    assert!(
        stripped_output
            .report
            .source_map
            .iter()
            .all(|entry| { entry.source.source_id == 0 && entry.source.source_path.is_none() })
    );
}

#[test]
fn compiler_api_rejects_bare_fragments_and_implicit_main() {
    let error = Compiler::new()
        .compile_source("fn main() {}")
        .expect_err("deployable source requires a named source unit");
    assert!(error.contains("exactly one"), "unexpected error: {error}");
}

#[test]
fn selected_max_cycles_is_embedded_in_artifact() {
    let opts = CompilerOptions {
        max_cycles: 42,
        ..CompilerOptions::default()
    };
    let compiler = Compiler::new_with_options(opts);
    let src = include_str!("../../test_sources/002_selected_max_cycles_is_e.ko");
    let code = compiler.compile_source(src).expect("compile");
    let parsed = ProgramMetadata::parse(&code).expect("parse meta");
    assert_eq!(parsed.metadata.max_cycles, 42);
}

#[test]
fn zero_max_cycles_is_rejected_before_artifact_generation() {
    let compiler = Compiler::new_with_options(CompilerOptions {
        max_cycles: 0,
        ..CompilerOptions::default()
    });
    let error = compiler
        .compile_source("seiyaku InvalidBudget { hajimari() {} }")
        .expect_err("zero cycle ceiling must fail closed");
    assert!(error.contains("K4001"), "unexpected error: {error}");
    assert!(
        error.contains("max_cycles ceiling must be greater than zero"),
        "unexpected error: {error}"
    );
}

#[test]
fn loop_phi_lowering_is_deterministic() {
    let compiler = Compiler::new();
    let src = include_str!("../../test_sources/003_loop_phi_lowering_is_det.ko");
    let first = compiler.compile_source(src).expect("first compile");
    for _ in 0..8 {
        let next = compiler.compile_source(src).expect("repeat compile");
        assert_eq!(next, first);
    }
}

#[test]
fn emit_addi_zero_uses_addi_copy() {
    let mut code = Vec::new();
    emit_addi(&mut code, 5, 7, 0);
    assert_eq!(code.len(), 4);
    let word = u32::from_le_bytes(code[..4].try_into().unwrap());
    assert_eq!(
        word,
        encoding::wide::encode_ri(instruction::wide::arithmetic::ADDI, 5, 7, 0)
    );
}

#[test]
fn emit_addi_combines_a_small_immediate_with_the_initial_copy() {
    let mut code = Vec::new();
    emit_addi(&mut code, 5, 7, 42);
    assert_eq!(code.len(), 4);
    let word = u32::from_le_bytes(code.try_into().expect("one addi word"));
    assert_eq!(
        word,
        encoding::wide::encode_ri(instruction::wide::arithmetic::ADDI, 5, 7, 42)
    );
}

#[derive(Clone, Copy)]
enum IndexedMemoryAccess {
    Load,
    Store,
}

fn assert_uses_bounded_indexed_offset(access: IndexedMemoryAccess) {
    let mut code = Vec::new();
    let fixups = LiteralFixups::default();
    let offset = WIDE_IMM_MAX as i64 + 1;
    match access {
        IndexedMemoryAccess::Load => {
            emit_load64(&mut code, &fixups, 5, 6, offset, None).expect("emit load64");
        }
        IndexedMemoryAccess::Store => {
            emit_store64(&mut code, &fixups, 6, 5, offset, 7).expect("emit store64");
        }
    }
    let recorded = fixups.into_inner();
    assert_eq!(recorded.len(), 1);
    if matches!(access, IndexedMemoryAccess::Load) {
        assert_eq!(recorded[0].0, 0);
        assert_eq!(recorded[0].1, super::LITERAL_SHIFT_REG);
        assert_eq!((recorded[0].2).0, DataKind::I64);
    }
    patch_indexed_literal_load(
        &mut code,
        recorded[0].0,
        recorded[0].1,
        0,
        ivm_abi::metadata::LiteralKindV1::I64,
    );
    let words = instruction_words(&code);
    assert_eq!(words.len(), 3);
    assert_eq!(
        instruction::wide::opcode(words[0]),
        instruction::wide::memory::LDI64
    );
    assert_eq!(
        instruction::wide::opcode(words[1]),
        instruction::wide::arithmetic::ADD
    );
    assert_eq!(
        instruction::wide::opcode(words[2]),
        match access {
            IndexedMemoryAccess::Load => instruction::wide::memory::LOAD64,
            IndexedMemoryAccess::Store => instruction::wide::memory::STORE64,
        }
    );
}

#[test]
fn emit_load64_uses_bounded_indexed_offset() {
    assert_uses_bounded_indexed_offset(IndexedMemoryAccess::Load);
}

#[test]
fn emit_store64_uses_bounded_indexed_offset() {
    assert_uses_bounded_indexed_offset(IndexedMemoryAccess::Store);
}

#[test]
fn stack_slot_offsets_do_not_truncate_large_offsets() {
    let offset = i16::MAX as usize + 2048;
    let bytes = stack_slot_offset_bytes(8, offset);
    assert_eq!(bytes, 8i64 + offset as i64);
    assert!(bytes > i16::MAX as i64);
}

#[test]
fn stack_frame_alignment_is_checked_and_includes_odd_eight_byte_prefixes() {
    for (unpadded, expected) in [(0, 0), (8, 16), (16, 16), (24, 32), (4097, 4112)] {
        assert_eq!(
            checked_align_stack_frame_size(unpadded),
            Ok(expected),
            "unexpected alignment for {unpadded} bytes"
        );
    }
    assert!(checked_align_stack_frame_size(usize::MAX).is_err());
}

#[test]
fn indexed_literal_fixup_is_one_word() {
    let mut code = Vec::new();
    let start = reserve_word(&mut code);
    patch_literal_load(&mut code, start, 5, u16::MAX);
    assert_eq!(code.len(), 4);
    let word = u32::from_le_bytes(code[start..start + 4].try_into().unwrap());
    let (op, rd, index) = encoding::wide::decode_literal(word);
    assert_eq!(op, instruction::wide::memory::LDLIT);
    assert_eq!(rd, 5);
    assert_eq!(index, u16::MAX);
}

#[test]
fn far_jump_fixup_uses_one_word_signed24_transfer() {
    let mut code = Vec::new();
    let start = super::reserve_word(&mut code);
    super::patch_jump_transfer(&mut code, start, 200_000).expect("patch far jump");
    assert_eq!(code.len(), 4);
    let word = u32::from_le_bytes(code.try_into().unwrap());
    assert_eq!(
        instruction::wide::opcode(word),
        instruction::wide::control::JMP
    );
    assert_eq!(instruction::wide::imm24(word), 50_000);
}

#[test]
fn trampoline_jump_is_always_non_linking_and_range_checked() {
    let mut code = vec![0_u8; 4];
    super::patch_trampoline_jump(&mut code, 0, 4).expect("patch near trampoline hop");
    let word = u32::from_le_bytes(code.try_into().unwrap());
    assert_eq!(
        instruction::wide::opcode(word),
        instruction::wide::control::JMP,
        "even a near trampoline hop must not use a link-writing opcode"
    );
    assert_eq!(instruction::wide::imm24(word), 1);

    let mut code = vec![0_u8; 4];
    let first_out_of_range = 0x80_0000usize * 4;
    let error = super::patch_trampoline_jump(&mut code, 0, first_out_of_range)
        .expect_err("trampoline hops beyond signed24 must fail closed");
    assert!(error.contains("signed 24-bit word range"), "{error}");
}

#[test]
fn near_call_fixup_is_one_word_jal() {
    let mut code = Vec::new();
    let start = super::reserve_word(&mut code);
    super::patch_call_transfer(&mut code, start, start + 16).expect("patch near call");

    assert_eq!(code.len(), 4);
    let call_word = u32::from_le_bytes(code[start..start + 4].try_into().unwrap());
    assert_eq!(
        call_word,
        super::encode_jal(1, 16).expect("encode short call")
    );
}

#[test]
fn far_call_fixup_uses_one_word_signed24_transfer() {
    let mut code = Vec::new();
    let start = super::reserve_word(&mut code);
    super::patch_call_transfer(&mut code, start, 200_000).expect("patch far call");
    assert_eq!(code.len(), 4);
    let word = u32::from_le_bytes(code.try_into().unwrap());
    assert_eq!(
        instruction::wide::opcode(word),
        instruction::wide::control::JALS
    );
    assert_eq!(instruction::wide::imm24(word), 50_000);
}

#[test]
fn transfer_beyond_signed24_is_deferred_instead_of_rejected() {
    let mut code = Vec::new();
    let at = reserve_word(&mut code);
    let target = (0x80_0000usize + 1) * 4;
    let mut deferred = Vec::new();

    super::patch_or_defer_transfer(&mut code, at, target, TransferKind::Call, &mut deferred)
        .expect("far call must be deferred");

    assert_eq!(deferred.len(), 1);
    assert_eq!(deferred[0].at, at);
    assert_eq!(deferred[0].target, target);
    assert_eq!(deferred[0].kind, TransferKind::Call);
    assert_eq!(
        u32::from_le_bytes(code.try_into().unwrap()),
        super::encode_nop()
    );
}

#[test]
fn ordinary_control_relaxation_is_byte_identical() {
    let mut code = Vec::new();
    push_word(&mut code, encode_jal(0, 8).expect("short jump must encode"));
    push_word(&mut code, encode_nop());
    push_word(&mut code, encoding::wide::encode_halt());
    let expected = code.clone();

    let (relaxed, offsets) =
        relax_control_transfers_with_trampolines(code, &[], 32).expect("relax near code");

    assert_eq!(relaxed, expected);
    assert!(offsets.islands.is_empty());
    assert_eq!(offsets.entry(8), 8);
    assert_eq!(offsets.instruction(8), 8);
}

#[test]
fn trampoline_relaxation_rejects_duplicate_or_out_of_image_fixups() {
    let code = encoding::wide::encode_halt().to_le_bytes().to_vec();
    let duplicate = DeferredTransfer {
        at: 0,
        target: 0,
        kind: TransferKind::Jump,
    };
    assert!(
        relax_control_transfers_with_trampolines(code.clone(), &[duplicate, duplicate], 32,)
            .expect_err("duplicate fixup sources must fail")
            .contains("duplicate")
    );
    assert!(
        relax_control_transfers_with_trampolines(
            code,
            &[DeferredTransfer {
                at: 0,
                target: 4,
                kind: TransferKind::Jump,
            }],
            32,
        )
        .expect_err("out-of-image target must fail")
        .contains("outside")
    );
}

#[test]
fn deferred_far_jump_uses_sparse_direct_trampoline_chain() {
    let mut code = Vec::new();
    let source = reserve_word(&mut code);
    for _ in 0..31 {
        push_word(&mut code, encode_nop());
    }
    let target = code.len();
    push_word(&mut code, encoding::wide::encode_halt());
    let deferred = [DeferredTransfer {
        at: source,
        target,
        kind: TransferKind::Jump,
    }];

    let (relaxed, offsets) =
        relax_control_transfers_with_trampolines(code, &deferred, 32).expect("relax deferred jump");
    assert!(offsets.islands.len() >= 3);
    assert_eq!(
        relaxed.len(),
        33 * 4 + offsets.islands.len() * TRAMPOLINE_ISLAND_BYTES
    );

    let mut pc = offsets.instruction(source);
    let expected_target = offsets.entry(target);
    for _ in 0..=offsets.islands.len() {
        let word = u32::from_le_bytes(relaxed[pc..pc + 4].try_into().unwrap());
        assert!(matches!(
            instruction::wide::opcode(word),
            instruction::wide::control::JAL | instruction::wide::control::JMP
        ));
        let offset_words = match instruction::wide::opcode(word) {
            instruction::wide::control::JAL => i64::from(instruction::wide::imm16(word)),
            instruction::wide::control::JMP => i64::from(instruction::wide::imm24(word)),
            _ => unreachable!(),
        };
        pc = decoded_control_target(pc, offset_words).expect("valid trampoline target");
    }
    assert_eq!(pc, expected_target);
    let halt = u32::from_le_bytes(relaxed[pc..pc + 4].try_into().unwrap());
    assert_eq!(
        instruction::wide::opcode(halt),
        instruction::wide::control::HALT
    );
    assert!(relaxed.chunks_exact(4).all(|word| {
        !matches!(
            instruction::wide::opcode(u32::from_le_bytes(word.try_into().unwrap())),
            instruction::wide::control::JR | instruction::wide::control::JALR
        )
    }));
}

#[test]
fn deferred_far_call_links_once_and_trampolines_without_relinking() {
    let mut code = Vec::new();
    let source = reserve_word(&mut code);
    for _ in 0..23 {
        push_word(&mut code, encode_nop());
    }
    let target = code.len();
    push_word(&mut code, encoding::wide::encode_halt());
    let deferred = [DeferredTransfer {
        at: source,
        target,
        kind: TransferKind::Call,
    }];

    let (relaxed, offsets) =
        relax_control_transfers_with_trampolines(code, &deferred, 24).expect("relax deferred call");
    let source = offsets.instruction(source);
    let source_word =
        u32::from_le_bytes(relaxed[source..source + 4].try_into().expect("source word"));
    assert!(matches!(
        instruction::wide::opcode(source_word),
        instruction::wide::control::JAL | instruction::wide::control::JALS
    ));
    if instruction::wide::opcode(source_word) == instruction::wide::control::JAL {
        assert_eq!(instruction::wide::rd(source_word), 1);
    }
    for island in &offsets.islands {
        let at = offsets.island_instruction(*island);
        let word = u32::from_le_bytes(relaxed[at..at + 4].try_into().unwrap());
        assert_eq!(
            instruction::wide::opcode(word),
            instruction::wide::control::JMP,
            "trampoline hops must preserve the original return address"
        );
    }
}

#[test]
fn indexed_literal_count_accepts_full_u16_domain() {
    assert!(super::validate_literal_count(usize::from(u16::MAX) + 1).is_ok());
    assert!(super::validate_literal_count(usize::from(u16::MAX) + 2).is_err());
}

#[test]
fn literal_and_call_heavy_minimal_program_has_no_stub_padding() {
    let source = include_str!("../../test_sources/004_literal_and_call_heavy_m.ko");
    let (bytes, _manifest, report) = test_mode_compiler()
        .compile_source_with_manifest_and_report(source)
        .expect("compile compact literal/call program");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse compact program metadata");
    assert!(
        parsed.contract_debug.is_none(),
        "deployable V1 artifacts must not embed DBG1"
    );
    assert!(
        !report.source_map.is_empty(),
        "source maps remain available in the compile-report sidecar"
    );
    assert_eq!(
        report.artifact_hash,
        crate::metadata::contract_code_hash(&bytes)
    );
    let code = &bytes[parsed.code_offset..];
    let words = instruction_words(code);

    assert!(
        words
            .iter()
            .any(|word| instruction::wide::opcode(*word) == instruction::wide::memory::LDLIT),
        "literal return must use indexed LDLIT"
    );
    assert!(
        words.iter().all(|word| *word != super::encode_nop()),
        "all one-word relocation placeholders must be patched"
    );
    assert!(
        code.len() <= 128,
        "minimal literal/call code unexpectedly retained relocation padding: {} bytes",
        code.len()
    );
}

#[test]
fn parameterized_entrypoint_emits_one_argument_record_decode() {
    let source = include_str!("../../test_sources/005_parameterized_entrypoint.ko");
    let bytes = test_mode_compiler()
        .compile_source(source)
        .expect("compile parameterized entrypoint");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse argument program metadata");
    let words = instruction_words(&bytes[parsed.code_offset..]);

    let record_decodes = words
        .iter()
        .filter(|word| {
            instruction::wide::opcode(**word) == instruction::wide::system::SYSTEM
                && encoding::wide::decode_syscallx(**word)
                    == syscalls::SYSCALL_DECODE_ARGUMENT_RECORD
        })
        .count();
    assert_eq!(record_decodes, 1, "public payload must be decoded once");

    let typed_getters = [
        syscalls::SYSCALL_JSON_GET_INT,
        syscalls::SYSCALL_JSON_GET_DECIMAL,
        syscalls::SYSCALL_JSON_GET_QUANTITY,
        syscalls::SYSCALL_JSON_GET_JSON,
        syscalls::SYSCALL_JSON_GET_NAME,
        syscalls::SYSCALL_JSON_GET_ACCOUNT_ID,
        syscalls::SYSCALL_JSON_GET_NFT_ID,
        syscalls::SYSCALL_JSON_GET_BLOB_HEX,
        syscalls::SYSCALL_JSON_GET_ASSET_DEFINITION_ID,
    ];
    assert!(words.iter().all(|word| {
        instruction::wide::opcode(*word) != instruction::wide::system::SYSTEM
            || !typed_getters.contains(&encoding::wide::decode_syscallx(*word))
    }));
}

#[test]
fn sum_type_join_fallbacks_do_not_become_false_constant_facts() {
    let source = include_str!("../../test_sources/006_sum_type_join_fallbacks_.ko");
    let bytes = test_mode_compiler()
        .compile_source(source)
        .expect("compile sum-type join fixture");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse sum-type join metadata");
    let add_count = bytes[parsed.code_offset..]
        .chunks_exact(4)
        .map(|chunk| u32::from_le_bytes(chunk.try_into().expect("instruction word")))
        .filter(|word| {
            instruction::wide::opcode(*word) == instruction::wide::system::SYSTEM
                && encoding::wide::decode_syscallx(*word) == syscalls::SYSCALL_INT_ADD
        })
        .count();
    assert_eq!(
        add_count, 1,
        "dynamic Option/Result joins must retain the checked source addition"
    );
}

#[test]
fn mint_trigger_takes_amount_from_one_typed_argument_record() {
    let source = include_str!("../../../samples/mint_rose_trigger.ko");
    let output = test_mode_compiler()
        .compile_source_output(source, None)
        .expect("compile typed mint trigger callback");
    let bytes = output.artifact;
    let parsed = ProgramMetadata::parse(&bytes).expect("parse trigger metadata");
    assert!(
        parsed.contract_interface.is_none(),
        "local test harness must keep its interface in the sidecar"
    );
    let run = find_embedded_entrypoint(&output.contract_interface.entrypoints, "run");
    let schema = run
        .argument_schema
        .as_ref()
        .expect("typed trigger argument schema");
    assert_eq!(schema.fields.len(), 1);
    assert_eq!(schema.fields[0].name, "val");
    assert!(matches!(
        schema.fields[0].ty.nodes.as_slice(),
        [ivm_abi::entrypoint::EntrypointValueTypeNodeV1::Leaf(
            ivm_abi::entrypoint::EntrypointValueKindV1::Quantity
        )]
    ));

    let words = instruction_words(&bytes[parsed.code_offset..]);
    let record_decodes = words
        .iter()
        .filter(|word| {
            instruction::wide::opcode(**word) == instruction::wide::system::SYSTEM
                && encoding::wide::decode_syscallx(**word)
                    == syscalls::SYSCALL_DECODE_ARGUMENT_RECORD
        })
        .count();
    assert_eq!(record_decodes, 1, "trigger arguments must be decoded once");
    assert!(words.iter().all(|word| {
        instruction::wide::opcode(*word) != instruction::wide::system::SYSTEM
            || encoding::wide::decode_syscallx(*word) != syscalls::SYSCALL_JSON_GET_QUANTITY
    }));
}

fn call_graph_function(name: &str, instructions: Vec<ir::Instr>) -> ir::Function {
    ir::Function {
        name: name.to_owned(),
        params: Vec::new(),
        blocks: vec![ir::BasicBlock {
            label: ir::Label(0),
            instrs: instructions,
            terminator: ir::Terminator::Return(None),
        }],
        entry: ir::Label(0),
        location: crate::ast::SourceLocation { line: 1, column: 1 },
    }
}

fn direct_call(callee: &str) -> ir::Instr {
    ir::Instr::Call {
        callee: callee.to_owned(),
        args: Vec::new(),
        dest: None,
    }
}

#[test]
fn access_hints_propagate_transitively_through_helper_calls() {
    let program = ir::Program {
        functions: vec![
            call_graph_function("entry", vec![direct_call("middle")]),
            call_graph_function("middle", vec![direct_call("leaf")]),
            call_graph_function("leaf", Vec::new()),
        ],
    };
    let mut access_sets = vec![super::AccessSets::default(); 3];
    access_sets[2].reads.insert("state:secret".to_owned());
    access_sets[2]
        .writes
        .insert(super::STATE_WILDCARD_KEY.to_owned());
    let mut hint_skips = vec![IndexSet::new(); 3];
    hint_skips[2].insert(super::HINT_SKIP_DYNAMIC_STATE_PATH.to_owned());

    super::propagate_transitive_access_hints(&program, &mut access_sets, &mut hint_skips);

    for index in [0, 1] {
        assert!(access_sets[index].reads.contains("state:secret"));
        assert!(
            access_sets[index]
                .writes
                .contains(super::STATE_WILDCARD_KEY)
        );
        assert!(
            hint_skips[index].contains(super::HINT_SKIP_DYNAMIC_STATE_PATH),
            "callee incompleteness must propagate to caller {index}"
        );
    }
}

#[test]
fn access_hint_fixed_point_handles_recursive_ir_cycles() {
    let program = ir::Program {
        functions: vec![
            call_graph_function("left", vec![direct_call("right")]),
            call_graph_function("right", vec![direct_call("left")]),
        ],
    };
    let mut access_sets = vec![super::AccessSets::default(); 2];
    access_sets[0].reads.insert("state:left".to_owned());
    access_sets[1].writes.insert("state:right".to_owned());
    let mut hint_skips = vec![IndexSet::new(); 2];

    super::propagate_transitive_access_hints(&program, &mut access_sets, &mut hint_skips);

    for access in &access_sets {
        assert!(access.reads.contains("state:left"));
        assert!(access.writes.contains("state:right"));
    }
}

#[test]
fn unresolved_and_indirect_calls_are_conservative() {
    let program = ir::Program {
        functions: vec![
            call_graph_function("unresolved", vec![direct_call("missing")]),
            call_graph_function(
                "indirect",
                vec![ir::Instr::InvokeEntrypointAs {
                    dest: Some(ir::Temp(0)),
                    actor: ir::Temp(1),
                    entrypoint: ir::Temp(2),
                    payload: ir::Temp(3),
                    returns_pointer: false,
                }],
            ),
        ],
    };
    let mut access_sets = vec![super::AccessSets::default(); 2];
    let mut hint_skips = vec![IndexSet::new(); 2];

    super::propagate_transitive_access_hints(&program, &mut access_sets, &mut hint_skips);

    for access_set in &access_sets {
        assert!(access_set.reads.contains(super::GLOBAL_WILDCARD_KEY));
        assert!(access_set.writes.contains(super::GLOBAL_WILDCARD_KEY));
    }
    assert!(hint_skips[0].contains(super::HINT_SKIP_INTERNAL_CALL_TARGET));
    assert!(hint_skips[1].contains(super::HINT_SKIP_CONTRACT_CALL_TARGET));
}

#[test]
fn entrypoint_hints_include_access_hidden_behind_helper_chain() {
    let source = include_str!("../../test_sources/007_entrypoint_hints_include.ko");
    let output = test_mode_compiler()
        .compile_source_output(source, None)
        .expect("compile helper-hidden state access");
    assert!(
        ProgramMetadata::parse(&output.artifact)
            .expect("parse artifact")
            .contract_interface
            .is_none(),
        "local test harness must keep its interface in the sidecar"
    );
    let run = find_embedded_entrypoint(&output.contract_interface.entrypoints, "run");

    assert!(run.write_keys.contains(&"state:counter".to_owned()));
    assert_embedded_access_hints_complete(run);
}

#[test]
fn entrypoint_hints_inherit_helper_incompleteness() {
    let source = include_str!("../../test_sources/008_entrypoint_hints_inherit.ko");
    let output = test_mode_compiler()
        .compile_source_output(source, None)
        .expect("compile helper-hidden dynamic access");
    assert!(
        ProgramMetadata::parse(&output.artifact)
            .expect("parse artifact")
            .contract_interface
            .is_none(),
        "local test harness must keep its interface in the sidecar"
    );
    let run = find_embedded_entrypoint(&output.contract_interface.entrypoints, "run");

    assert_eq!(run.access_hints_complete, Some(false));
    assert!(
        run.access_hints_skipped
            .contains(&super::HINT_SKIP_DYNAMIC_STATE_PATH.to_owned())
    );
}

#[test]
fn unknown_state_path_call_before_literal_keeps_helper_hints_conservative() {
    let source = include_str!("../../test_sources/009_unknown_state_path_call_.ko");
    let output = test_mode_compiler()
        .compile_source_output(source, None)
        .expect("compile mixed dynamic/literal helper calls");

    for name in ["dynamic", "literal"] {
        let entrypoint = find_embedded_entrypoint(&output.contract_interface.entrypoints, name);
        assert_eq!(
            entrypoint.read_keys,
            vec![
                super::STATE_WILDCARD_KEY.to_owned(),
                format!("state:{}", ir::TEST_TRIGGER_EVENT_OVERRIDE_KEY),
            ],
            "the dynamic fallback must not hide the compiler-owned test-input read"
        );
        assert_eq!(entrypoint.access_hints_complete, Some(false));
        assert!(
            entrypoint
                .access_hints_skipped
                .contains(&super::HINT_SKIP_DYNAMIC_STATE_PATH.to_owned())
        );
    }
}

#[test]
fn encode_addi_rejects_out_of_range_immediate() {
    let imm = (WIDE_IMM_MAX + 1) as i16;
    assert!(super::encode_addi(1, 1, imm).is_err());
}

#[test]
fn parallel_abi_moves_preserve_cycles_and_are_deterministic() {
    let moves = vec![(10, 11), (11, 12), (12, 10), (13, 14)];
    let mut code = Vec::new();
    emit_parallel_register_moves(&mut code, moves.clone(), 27)
        .expect("emit parallel ABI move cycle");
    let mut second = Vec::new();
    emit_parallel_register_moves(&mut second, moves, 27).expect("repeat parallel ABI move cycle");
    assert_eq!(code, second);

    let mut registers = [0u64; 32];
    registers[10] = 10;
    registers[11] = 11;
    registers[12] = 12;
    registers[13] = 13;
    registers[14] = 14;
    for word in code.chunks_exact(4) {
        let word = u32::from_le_bytes(word.try_into().expect("instruction word"));
        let (opcode, destination, source, immediate) = encoding::wide::decode_ri(word);
        assert_eq!(opcode, instruction::wide::arithmetic::ADDI);
        assert_eq!(immediate, 0);
        registers[usize::from(destination)] = registers[usize::from(source)];
    }
    assert_eq!(registers[10], 11);
    assert_eq!(registers[11], 12);
    assert_eq!(registers[12], 10);
    assert_eq!(registers[13], 14);
}

#[test]
fn private_numeric_valcom_staging_preserves_cross_aliased_operands() {
    let mut code = Vec::new();
    emit_private_numeric_valcom_arguments(&mut code, 11, 10, 29)
        .expect("stage cross-aliased private commitment operands");

    let mut registers = [0u64; 32];
    registers[10] = 101;
    registers[11] = 202;
    for word in code.chunks_exact(4) {
        let (opcode, destination, source, immediate) = encoding::wide::decode_ri(
            u32::from_le_bytes(word.try_into().expect("instruction word")),
        );
        assert_eq!(opcode, instruction::wide::arithmetic::ADDI);
        assert_eq!(immediate, 0);
        registers[usize::from(destination)] = registers[usize::from(source)];
    }
    assert_eq!(registers[10], 202);
    assert_eq!(registers[11], 101);
}

#[test]
fn get_private_input_staging_preserves_index_aliased_with_kind_register() {
    for kind in [
        ivm_abi::private_input::PrivateInputKindV1::Int,
        ivm_abi::private_input::PrivateInputKindV1::Decimal,
        ivm_abi::private_input::PrivateInputKindV1::Quantity,
    ] {
        let mut code = Vec::new();
        emit_get_private_input_arguments(&mut code, 11, kind, 29)
            .expect("stage private-input index and kind");

        let mut registers = [0u64; 32];
        registers[11] = 37;
        for word in code.chunks_exact(4) {
            let (opcode, destination, source, immediate) = encoding::wide::decode_ri(
                u32::from_le_bytes(word.try_into().expect("instruction word")),
            );
            assert_eq!(opcode, instruction::wide::arithmetic::ADDI);
            registers[usize::from(destination)] =
                registers[usize::from(source)].wrapping_add_signed(i64::from(immediate));
        }
        assert_eq!(registers[10], 37);
        assert_eq!(registers[11], kind.tag());
    }
}

#[test]
fn private_numeric_staging_rejects_reserved_scratch_aliases_without_emitting_code() {
    let mut commitment_code = Vec::new();
    let commitment_error = emit_private_numeric_valcom_arguments(&mut commitment_code, 29, 10, 29)
        .expect_err("commitment source must not alias staging scratch");
    assert!(commitment_error.contains("reserved scratch register"));
    assert!(commitment_code.is_empty());

    let mut private_input_code = Vec::new();
    let private_input_error = emit_get_private_input_arguments(
        &mut private_input_code,
        29,
        ivm_abi::private_input::PrivateInputKindV1::Int,
        29,
    )
    .expect_err("private-input index must not alias staging scratch");
    assert!(private_input_error.contains("reserved scratch register"));
    assert!(private_input_code.is_empty());
}

#[test]
fn encode_load64_rejects_out_of_range_offset() {
    let imm = (WIDE_IMM_MAX + 1) as i16;
    assert!(super::encode_load64_rv(1, 2, imm).is_err());
}

#[test]
fn encode_store64_rejects_out_of_range_offset() {
    let imm = (WIDE_IMM_MAX + 1) as i16;
    assert!(super::encode_store64_rv(1, 2, imm).is_err());
}

#[test]
fn encode_branch_rejects_unaligned_offsets() {
    assert!(super::encode_branch_rv(0x0, 1, 2, 2).is_err());
}

#[test]
fn encode_jal_rejects_unaligned_offsets() {
    assert!(super::encode_jal(0, 2).is_err());
}

#[test]
fn emit_load64_requires_scratch_when_rd_equals_base() {
    let mut code = Vec::new();
    let fixups = LiteralFixups::default();
    let err = emit_load64(&mut code, &fixups, 5, 5, 0, None).unwrap_err();
    assert!(err.contains("emit_load64 requires scratch"));
}

#[test]
fn emit_store64_requires_distinct_scratch() {
    let mut code = Vec::new();
    let fixups = LiteralFixups::default();
    let err = emit_store64(&mut code, &fixups, 5, 6, 256, 5).unwrap_err();
    assert!(err.contains("emit_store64 scratch"));
}

#[test]
fn decode_hex_or_raw_bytes_accepts_hex_prefix() {
    let bytes = super::decode_hex_or_raw_bytes("0x0a0b").expect("hex literal");
    assert_eq!(bytes, vec![0x0a, 0x0b]);
}

#[test]
fn decode_hex_or_raw_bytes_preserves_raw_text() {
    let bytes = super::decode_hex_or_raw_bytes("raw").expect("raw literal");
    assert_eq!(bytes, b"raw".to_vec());
}

#[test]
fn unary_neg_emits_exact_int_syscall() {
    let src = include_str!("../../test_sources/010_unary_neg_emits_exact_in.ko");
    let compiler = test_mode_compiler();
    let bytes = compiler.compile_source(src).expect("compile neg");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let mut found = false;
    for chunk in bytes[parsed.code_offset..].chunks_exact(4) {
        let word = u32::from_le_bytes(<[u8; 4]>::try_from(chunk).unwrap());
        if instruction::wide::opcode(word) == instruction::wide::system::SYSTEM
            && encoding::wide::decode_syscallx(word) == syscalls::SYSCALL_INT_NEG
        {
            found = true;
            break;
        }
    }
    assert!(found, "expected INT_NEG syscall in compiled code");
}

#[test]
fn signed_comparison_plans_match_i64_ordering_boundaries() {
    let values = [i64::MIN, i64::MIN + 1, -1, 0, 1, i64::MAX - 1, i64::MAX];
    for op in [BinaryOp::Lt, BinaryOp::Le, BinaryOp::Gt, BinaryOp::Ge] {
        for left in values {
            for right in values {
                let expected = match op {
                    BinaryOp::Lt => left < right,
                    BinaryOp::Le => left <= right,
                    BinaryOp::Gt => left > right,
                    BinaryOp::Ge => left >= right,
                    _ => unreachable!(),
                };
                let register = |index| match index {
                    0 => left,
                    1 => right,
                    _ => panic!("unexpected comparison-plan register {index}"),
                };
                let (cmp_left, cmp_right, invert) =
                    super::signed_compare_plan(op, 0, 1).expect("signed comparison plan");
                let comparison = register(cmp_left) < register(cmp_right);
                assert_eq!(
                    comparison ^ invert,
                    expected,
                    "value plan mismatch for {left} {op:?} {right}"
                );

                let (funct3, branch_left, branch_right) =
                    super::signed_branch_plan(op, 0, 1).expect("signed branch plan");
                let branch = match funct3 {
                    0x4 => register(branch_left) < register(branch_right),
                    0x5 => register(branch_left) >= register(branch_right),
                    _ => panic!("unexpected signed branch selector {funct3}"),
                };
                assert_eq!(
                    branch, expected,
                    "branch plan mismatch for {left} {op:?} {right}"
                );
            }
        }
    }
}

#[test]
fn adaptive_int_comparisons_use_exact_numeric_syscalls() {
    let src = include_str!("../../test_sources/011_adaptive_int_comparisons.ko");
    let bytes = test_mode_compiler()
        .compile_source(src)
        .expect("compile signed comparisons");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let words = instruction_words(&bytes[parsed.code_offset..]);

    for syscall in [
        syscalls::SYSCALL_INT_LT,
        syscalls::SYSCALL_INT_LE,
        syscalls::SYSCALL_INT_GT,
        syscalls::SYSCALL_INT_GE,
    ] {
        assert!(
            words.iter().any(|word| {
                instruction::wide::opcode(*word) == instruction::wide::system::SYSTEM
                    && encoding::wide::decode_syscallx(*word) == syscall
            }),
            "missing exact adaptive-int comparison syscall {}",
            syscalls::syscall_name(syscall).unwrap_or("UNKNOWN")
        );
    }
    assert!(
        words.iter().all(|word| {
            !matches!(
                instruction::wide::opcode(*word),
                instruction::wide::arithmetic::SLT
                    | instruction::wide::control::BLT
                    | instruction::wide::control::BGE
                    | instruction::wide::arithmetic::SUB
                    | instruction::wide::arithmetic::SRA
            )
        }),
        "adaptive int pointers must never enter scalar signed comparison opcodes"
    );
}

#[test]
fn logical_operators_emit_control_flow_instead_of_eager_bitwise_ops() {
    let src = include_str!("../../test_sources/012_logical_operators_emit_c.ko");
    let bytes = test_mode_compiler()
        .compile_source(src)
        .expect("compile short-circuit expressions");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let opcodes = bytes[parsed.code_offset..]
        .chunks_exact(4)
        .map(|chunk| {
            instruction::wide::opcode(u32::from_le_bytes(
                chunk.try_into().expect("instruction word"),
            ))
        })
        .collect::<Vec<_>>();

    assert!(
        opcodes.contains(&instruction::wide::control::BNE),
        "logical expressions must branch before the right-hand side"
    );
    assert!(
        !opcodes.contains(&instruction::wide::arithmetic::AND),
        "logical && must not compile to eager bitwise AND"
    );
    assert!(
        !opcodes.contains(&instruction::wide::arithmetic::OR),
        "logical || must not compile to eager bitwise OR"
    );
}

#[test]
fn get_quantity_emits_typed_option_quantity_syscall() {
    let src = include_str!("../../test_sources/013_get_quantity_emits_typed.ko");
    let compiler = test_mode_compiler();
    let bytes = compiler.compile_source(src).expect("compile get_quantity");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let needle =
        encoding::wide::encode_syscallx(ivm_abi::syscalls::SYSCALL_JSON_GET_QUANTITY).to_le_bytes();
    assert!(
        bytes[parsed.code_offset..]
            .windows(needle.len())
            .any(|window| window == needle),
        "expected JSON_GET_QUANTITY syscall in compiled code"
    );
}

#[test]
fn get_asset_definition_id_emits_asset_definition_syscall() {
    let src = include_str!("../../test_sources/014_get_asset_definition_id_.ko");
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(src)
        .expect("compile get_asset_definition_id");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let needle = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        ivm_abi::syscalls::SYSCALL_JSON_GET_ASSET_DEFINITION_ID as u8,
    )
    .to_le_bytes();
    assert!(
        bytes[parsed.code_offset..]
            .windows(needle.len())
            .any(|window| window == needle),
        "expected JSON_GET_ASSET_DEFINITION_ID syscall in compiled code"
    );
}

#[test]
fn native_escrow_builtins_emit_escrow_syscalls() {
    let src = include_str!("../../test_sources/015_native_escrow_builtins_e.ko");
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(src)
        .expect("compile native escrow builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_ESCROW_OPEN_OFFER,
                "ESCROW_OPEN_OFFER",
            ),
            (ivm_abi::syscalls::SYSCALL_ESCROW_ACCEPT, "ESCROW_ACCEPT"),
            (
                ivm_abi::syscalls::SYSCALL_ESCROW_MARK_PAYMENT_SENT,
                "ESCROW_MARK_PAYMENT_SENT",
            ),
            (ivm_abi::syscalls::SYSCALL_ESCROW_RELEASE, "ESCROW_RELEASE"),
            (ivm_abi::syscalls::SYSCALL_ESCROW_CANCEL, "ESCROW_CANCEL"),
            (
                ivm_abi::syscalls::SYSCALL_ESCROW_OPEN_DISPUTE,
                "ESCROW_OPEN_DISPUTE",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ESCROW_RESOLVE_DISPUTE,
                "ESCROW_RESOLVE_DISPUTE",
            ),
        ],
        "escrow syscall id fits in u8",
    );
}

#[test]
fn native_anonymous_escrow_builtins_emit_escrow_syscalls() {
    let src = include_str!("../../test_sources/016_native_anonymous_escrow_.ko");
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(src)
        .expect("compile native anonymous escrow builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_ANONYMOUS_ESCROW_OPEN_OFFER,
                "ANONYMOUS_ESCROW_OPEN_OFFER",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ANONYMOUS_ESCROW_ACCEPT,
                "ANONYMOUS_ESCROW_ACCEPT",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ANONYMOUS_ESCROW_MARK_PAYMENT_SENT,
                "ANONYMOUS_ESCROW_MARK_PAYMENT_SENT",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ANONYMOUS_ESCROW_RELEASE,
                "ANONYMOUS_ESCROW_RELEASE",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ANONYMOUS_ESCROW_CANCEL,
                "ANONYMOUS_ESCROW_CANCEL",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ANONYMOUS_ESCROW_OPEN_DISPUTE,
                "ANONYMOUS_ESCROW_OPEN_DISPUTE",
            ),
            (
                ivm_abi::syscalls::SYSCALL_ANONYMOUS_ESCROW_RESOLVE_DISPUTE,
                "ANONYMOUS_ESCROW_RESOLVE_DISPUTE",
            ),
        ],
        "anonymous escrow syscall id fits in u8",
    );
}

#[test]
fn native_escrow_builtins_report_literal_access_hints() {
    let asset_def = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
    let src = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn main() authorize("EscrowAdmin") {{
  let evidence = b"00";
  ledger::escrow::open_offer(
    offer: Name::parse("aitai_offer"),
    asset_definition: AssetDefinitionId::parse("{asset_def}"),
    amount: 10,
    evidence: evidence,
  );
  ledger::escrow::accept(Name::parse("aitai_offer"));
  ledger::escrow::mark_payment_sent(Name::parse("aitai_offer"));
  ledger::escrow::release(Name::parse("aitai_offer"));
  ledger::escrow::cancel(Name::parse("aitai_offer"));
  ledger::escrow::open_dispute(Name::parse("aitai_offer"), evidence);
  ledger::escrow::resolve_dispute(
    offer: Name::parse("aitai_offer"),
    buyer_amount: 6,
    seller_amount: 4,
    evidence: evidence,
  );
}}

}}
"#
    );
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile native escrow access hints");
    let hints = manifest
        .access_set_hints
        .expect("expected native escrow access hints");
    let escrow_hash = kotodama_escrow_hex("aitai_offer");
    for key in [
        format!("escrow_id:{escrow_hash}"),
        format!("asset_escrow:{escrow_hash}"),
        format!("asset_def:{asset_def}"),
        format!("asset:{asset_def}:$authority"),
    ] {
        assert!(hints.read_keys.contains(&key), "missing read key {key}");
        assert!(hints.write_keys.contains(&key), "missing write key {key}");
    }
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let main = find_entrypoint(&entrypoints, "main");
    assert_access_hints_complete(main);
}

#[test]
fn named_anonymous_escrow_builtins_report_literal_access_hints() {
    let src = include_str!("../../test_sources/017_named_anonymous_escrow_b.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile anonymous escrow access hints");
    let hints = manifest
        .access_set_hints
        .expect("expected anonymous escrow access hints");
    let escrow_hash = kotodama_escrow_hex("shielded_offer");
    for key in [
        format!("escrow_id:{escrow_hash}"),
        format!("anonymous_asset_escrow:{escrow_hash}"),
    ] {
        assert!(hints.read_keys.contains(&key), "missing read key {key}");
        assert!(hints.write_keys.contains(&key), "missing write key {key}");
    }

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let main = find_entrypoint(&entrypoints, "main");
    assert_access_hints_complete(main);
}

#[test]
fn literal_anonymous_escrow_request_reports_access_hints() {
    use iroha_data_model::{
        asset::AssetDefinitionId,
        isi::escrow::OpenAnonymousAssetEscrow,
        proof::{ProofAttachment, ProofBox, VerifyingKeyId},
    };

    let asset_def: AssetDefinitionId = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"
        .parse()
        .expect("asset definition");
    let escrow_name: iroha_data_model::name::Name = "shielded_offer".parse().expect("escrow name");
    let escrow_id = iroha_data_model::escrow::EscrowId::from_kotodama_name(&escrow_name);
    let backend = "halo2/ipa/poly-open".to_string();
    let proof = ProofAttachment::new_ref(
        backend.clone(),
        ProofBox::new(backend.clone(), vec![1, 2, 3]),
        VerifyingKeyId::new(backend, "escrow_vk"),
    );
    let request = OpenAnonymousAssetEscrow::new(
        escrow_id,
        asset_def.clone(),
        vec![[0x11; 32]],
        [0x22; 32],
        proof,
        None,
    );
    let payload = norito::to_bytes(&request).expect("encode anonymous escrow request");
    let payload_literal = kotodama_bytes_literal(&payload);
    let src = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn main() authorize("EscrowAdmin") {{
  ledger::escrow::anonymous::open_offer(b"{payload_literal}");
}}

}}
"#
    );

    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile literal anonymous escrow request");
    let hints = manifest
        .access_set_hints
        .expect("expected anonymous request access hints");
    let escrow_hash = kotodama_escrow_hex("shielded_offer");
    for key in [
        format!("escrow_id:{escrow_hash}"),
        format!("anonymous_asset_escrow:{escrow_hash}"),
        format!("zk_asset:{asset_def}"),
    ] {
        assert!(hints.read_keys.contains(&key), "missing read key {key}");
        assert!(hints.write_keys.contains(&key), "missing write key {key}");
    }
    let asset_def_key = format!("asset_def:{asset_def}");
    assert!(
        hints.read_keys.contains(&asset_def_key),
        "missing read key {asset_def_key}"
    );
    assert!(
        !hints.write_keys.contains(&asset_def_key),
        "anonymous escrow open should not write asset definition key {asset_def_key}"
    );

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let main = find_entrypoint(&entrypoints, "main");
    assert_access_hints_complete(main);
}

#[test]
fn soracloud_envelopes_and_host_calls_are_not_source_apis() {
    for source in [
        "fn main(SoracloudRequest request) {}",
        "fn main(SoracloudResponse response) {}",
    ] {
        let error = test_mode_compiler()
            .compile_source(&format!("seiyaku CompilerFixture {{ {source} }}"))
            .expect_err("opaque Soracloud capabilities must remain compiler-internal");
        assert!(
            error.contains("unknown type") || error.contains("unknown function or builtin"),
            "unexpected Soracloud surface error: {error}"
        );
    }

    assert_internal_source_names_rejected(&[
        "soracloud_request",
        "soracloud_response",
        "soracloud::read_committed_state",
        "soracloud::emit_state_mutation",
        "soracloud::emit_mailbox_message",
        "soracloud::append_journal",
        "soracloud::publish_checkpoint",
        "soracloud::read_secret",
        "soracloud::read_credential",
        "soracloud::egress_fetch",
        "soracloud::read_config",
        "soracloud::read_secret_envelope",
    ]);
}

#[test]
fn static_account_multisig_admin_builtins_emit_exact_account_hints() {
    let account = sample_account_literal();
    let src = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn main() authorize("CompilerFixture") {{
  let account = AccountId::parse("{account}");
  let signatory = Json::parse("\"ed012059C8A4DA1EBB5380F74ABA51F502714652FDCCE9611FAFB9904E4A3C4D382774\"");
  ledger::account::add_signatory(account, signatory);
  ledger::account::remove_signatory(account, signatory);
  ledger::account::set_quorum(account, 2);
}}

}}
"#
    );
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile account multisig admin builtins");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (ivm_abi::syscalls::SYSCALL_ADD_SIGNATORY, "ADD_SIGNATORY"),
            (
                ivm_abi::syscalls::SYSCALL_REMOVE_SIGNATORY,
                "REMOVE_SIGNATORY",
            ),
            (
                ivm_abi::syscalls::SYSCALL_SET_ACCOUNT_QUORUM,
                "SET_ACCOUNT_QUORUM",
            ),
        ],
        "account admin syscall id fits in u8",
    );

    let hints = manifest
        .access_set_hints
        .expect("expected static account multisig access hints");
    assert!(hints.read_keys.contains(&format!("account:{account}")));
    assert!(hints.write_keys.contains(&format!("account:{account}")));
    assert!(!hints.read_keys.contains(&ACCOUNT_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&ACCOUNT_WILDCARD_KEY.to_string()));
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
}

#[test]
fn dynamic_account_quorum_emits_checked_conversion_and_scoped_account_hints() {
    let src = include_str!("../../test_sources/025_dynamic_account_quorum_e.ko");
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile dynamic account quorum builtin");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    let set_quorum = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(ivm_abi::syscalls::SYSCALL_SET_ACCOUNT_QUORUM)
            .expect("account quorum syscall id fits in u8"),
    )
    .to_le_bytes();
    assert!(
        code.windows(set_quorum.len())
            .any(|window| window == set_quorum),
        "expected SET_ACCOUNT_QUORUM syscall in compiled code"
    );
    let int_to_u64 =
        encoding::wide::encode_syscallx(ivm_abi::syscalls::SYSCALL_INT_TRY_TO_U64).to_le_bytes();
    assert!(
        code.windows(int_to_u64.len())
            .any(|window| window == int_to_u64),
        "dynamic quorum must use checked int-to-u64 conversion"
    );

    let hints = manifest
        .access_set_hints
        .expect("expected dynamic account quorum access hints");
    assert!(hints.read_keys.contains(&ACCOUNT_WILDCARD_KEY.to_string()));
    assert!(hints.write_keys.contains(&ACCOUNT_WILDCARD_KEY.to_string()));
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
}

#[test]
fn account_balance_query_builtin_emits_balance_syscall_and_exact_reads() {
    let account = sample_account_literal();
    let asset_definition = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
    let src = format!(
        r#"
seiyaku CompilerFixture {{

view fn read() -> quantity {{
  let account = AccountId::parse("{account}");
  let asset = AssetDefinitionId::parse("{asset_definition}");
  return ledger::asset::balance(account, asset);
}}

}}
"#
    );
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile account balance query builtin");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];
    let needle = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(ivm_abi::syscalls::SYSCALL_GET_ACCOUNT_BALANCE)
            .expect("account balance syscall id fits in u8"),
    )
    .to_le_bytes();

    assert!(
        code.windows(needle.len()).any(|window| window == needle),
        "expected GET_ACCOUNT_BALANCE syscall in compiled code"
    );

    let entrypoints = manifest.entrypoints.expect("entrypoints must be present");
    let read = find_entrypoint(&entrypoints, "read");
    assert_access_hints_complete(read);
    assert!(read.write_keys.is_empty());
    assert!(read.read_keys.contains(&format!("account:{account}")));
    assert!(
        read.read_keys
            .contains(&format!("asset:{asset_definition}#{account}"))
    );
    assert!(
        read.read_keys
            .contains(&format!("asset_def:{asset_definition}"))
    );
}

#[test]
fn set_account_detail_builtin_emits_syscall_and_exact_access() {
    let account = sample_account_literal();
    let src = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn main() authorize("CompilerFixture") {{
  ledger::account::set_detail(
    account: AccountId::parse("{account}"),
    key: Name::parse("status"),
    value: Json::parse("{{}}"),
  );
  ledger::account::set_detail(
    account: AccountId::parse("{account}"),
    key: Name::parse("mirror"),
    value: Json::parse("{{}}"),
  );
}}

}}
"#
    );
    let compiler = test_mode_compiler();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile set_account_detail builtin");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let code = &bytes[parsed.code_offset..];

    assert_compiled_syscalls_present(
        code,
        &[
            (
                ivm_abi::syscalls::SYSCALL_INPUT_PUBLISH_TLV,
                "INPUT_PUBLISH_TLV",
            ),
            (
                ivm_abi::syscalls::SYSCALL_SET_ACCOUNT_DETAIL,
                "SET_ACCOUNT_DETAIL",
            ),
        ],
        "account-detail syscall id fits in u8",
    );

    let hints = manifest
        .access_set_hints
        .expect("expected account detail access hints");
    assert!(hints.read_keys.contains(&format!("account:{account}")));
    for key in ["status", "mirror"] {
        let detail = format!("account.detail:{account}:{key}");
        assert!(hints.read_keys.contains(&detail));
        assert!(hints.write_keys.contains(&detail));
    }
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
}
