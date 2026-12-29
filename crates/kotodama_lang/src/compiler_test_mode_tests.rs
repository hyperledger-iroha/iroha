use super::*;

#[test]
fn production_mode_rejects_test_functions_instead_of_stripping_them() {
    let src = include_str!("compiler/test_sources/181_production_mode_rejects_.ko");

    let production = Compiler::new_with_options(CompilerOptions::default());
    let error = production
        .compile_source_with_manifest_and_report(src)
        .expect_err("production mode must reject local test declarations");
    assert!(
        error.contains("E_TEST_ONLY_PRODUCTION"),
        "unexpected error: {error}"
    );

    let test_mode = Compiler::new_with_options(CompilerOptions {
        mode: CompilerMode::Test,
        ..CompilerOptions::default()
    });
    let (code, _manifest, report) = test_mode
        .compile_source_with_manifest_and_report(src)
        .expect("compile in test mode");
    let parsed = ProgramMetadata::parse(&code).expect("parse test harness metadata");
    assert_eq!(parsed.metadata.version_minor, 0);
    assert_eq!(parsed.metadata.abi_version, KOTODAMA_ABI_VERSION);
    assert!(
        parsed.contract_interface.is_none(),
        "local test harnesses must use the authenticated generic profile"
    );
    let mut stale_abi = code.clone();
    stale_abi[17] ^= 1;
    assert!(matches!(
        ProgramMetadata::parse(&stale_abi),
        Err(ivm_abi::VMError::ArtifactAbiHashMismatch { .. })
    ));
    assert!(
        report
            .source_map
            .iter()
            .any(|entry| entry.function_name == "smoke")
    );
    assert!(
        report
            .budget_report
            .iter()
            .any(|entry| entry.function_name == "smoke"),
        "a private #[test] function must be an executable root in test mode"
    );
    assert!(
        report
            .budget_report
            .iter()
            .all(|entry| entry.function_name != "helper"),
        "an ordinary unreachable private function must not become a test root"
    );

    let production_code = Compiler::new()
        .compile_source("seiyaku ProductionFixture { view fn inspect() {} }")
        .expect("compile production contract");
    let production_metadata =
        ProgramMetadata::parse(&production_code).expect("parse production metadata");
    assert_eq!(production_metadata.metadata.version_minor, 1);
    assert!(
        production_metadata.contract_interface.is_some(),
        "production contracts must retain their CNTR interface"
    );
}

#[test]
fn test_mode_public_entrypoints_report_the_injected_override_state_read() {
    let test_mode = Compiler::new_with_options(CompilerOptions {
        mode: CompilerMode::Test,
        ..CompilerOptions::default()
    });
    let output = test_mode
        .compile_source_output(
            "seiyaku Demo { view fn run(int count) -> int { return count + 1; } }",
            None,
        )
        .expect("compile test-mode public wrapper");
    let run = output
        .contract_interface
        .entrypoints
        .iter()
        .find(|entrypoint| entrypoint.name == "run")
        .expect("run descriptor");
    assert_eq!(
        run.read_keys,
        vec![format!("state:{}", ir::TEST_TRIGGER_EVENT_OVERRIDE_KEY)]
    );
    assert!(run.write_keys.is_empty());
    assert_eq!(run.access_hints_complete, Some(true));
}

#[test]
fn production_rejects_tests_before_resolving_test_only_helpers() {
    let test_only_call_src = r#"
        seiyaku Demo {
            kotoage fn run() authorize("Admin") {
                debug::info("run");
            }

            #[test]
            fn smoke() {
                let AccountId expected = context::authority();
                require_authority(expected);
            }
        }
        "#;

    let production = Compiler::new_with_options(CompilerOptions::default());
    let error = production
        .compile_source_with_manifest_and_report(test_only_call_src)
        .expect_err("production rejects tests before resolving their calls");
    assert!(
        error.contains("E_TEST_ONLY_PRODUCTION"),
        "unexpected error: {error}"
    );

    let test_mode = Compiler::new_with_options(CompilerOptions {
        mode: CompilerMode::Test,
        ..CompilerOptions::default()
    });
    let error = test_mode
        .compile_source(test_only_call_src)
        .expect_err("test mode must resolve the unknown helper without injection");
    assert!(
        error.contains("unknown function or builtin `require_authority`"),
        "unexpected error: {error}"
    );
}

#[test]
fn test_mode_helpers_emit_private_scallx_syscalls() {
    let src = r#"
        seiyaku Demo {
            kotoage fn run() authorize("Entry") {}

            #[test]
            fn smoke() {
                let _acct = test::actor_account("issuer");
                let _pk = test::actor_public_key("issuer");
                let _sig = test::actor_sign(actor: "issuer", payload: b"message");
                test::invoke_kotoage_as(
                    actor: "issuer",
                    kotoage: "run",
                    arguments: Json::parse("{}"),
                );
                test::expect_reject_as(
                    actor: "issuer",
                    kotoage: "run",
                    arguments: Json::parse("{}"),
                );
            }
        }
        "#;

    let compiler = Compiler::new_with_options(CompilerOptions {
        mode: CompilerMode::Test,
        ..CompilerOptions::default()
    });
    let code = compiler.compile_source(src).expect("compile test helpers");
    let metadata = ProgramMetadata::parse(&code).expect("parse metadata");
    let code_region = &code[metadata.code_offset..];

    for (builtin, syscall) in [
        (
            crate::builtins::Builtin::TestActorAccount,
            syscalls::SYSCALL_KOTO_TEST_ACTOR_ACCOUNT,
        ),
        (
            crate::builtins::Builtin::TestActorPublicKey,
            syscalls::SYSCALL_KOTO_TEST_ACTOR_PUBLIC_KEY,
        ),
        (
            crate::builtins::Builtin::TestActorSign,
            syscalls::SYSCALL_KOTO_TEST_ACTOR_SIGN,
        ),
        (
            crate::builtins::Builtin::TestInvokeEntrypointAs,
            syscalls::SYSCALL_KOTO_TEST_INVOKE_ENTRYPOINT_AS,
        ),
        (
            crate::builtins::Builtin::TestExpectRejectAs,
            syscalls::SYSCALL_KOTO_TEST_EXPECT_REJECT_AS,
        ),
    ] {
        assert_eq!(builtin.syscall(), Some(syscall), "{builtin:?}");
        let needle = encoding::wide::encode_syscallx(syscall).to_le_bytes();
        assert!(
            code_region
                .windows(needle.len())
                .any(|window| window == needle),
            "expected private Kotodama test syscall {syscall:#x} to use SCALLX"
        );
    }
}

#[test]
fn implicit_first_release_prelude_helpers_fail_closed() {
    for (name, call) in [
        (
            "require_authority",
            "require_authority(context::authority())",
        ),
        ("require_owner", "require_owner(context::authority())"),
        ("bps_fee", "bps_fee(10000, 25)"),
        ("checked_add_amount", "checked_add_amount(10, 5)"),
        ("checked_sub_amount", "checked_sub_amount(10, 5)"),
        (
            "require_json_int",
            "require_json_int(Json::parse(\"{}\"), Name::parse(\"value\"))",
        ),
    ] {
        let source = format!(
            "seiyaku Demo {{ kotoage fn probe() authorize(\"Probe\") {{ let _value = {call}; }} }}"
        );
        let error = Compiler::new()
            .compile_source(&source)
            .expect_err("implicit prelude helper must be unknown");
        assert!(
            error.contains(&format!("unknown function or builtin `{name}`")),
            "unexpected error for {name}: {error}"
        );
    }
}

#[test]
fn decimal_operators_use_extended_nominal_syscalls() {
    let source = include_str!("compiler/test_sources/182_decimal_operators_use_ex.ko");
    let code = Compiler::new()
        .compile_source(source)
        .expect("compile dynamic decimal operators");
    for syscall in [
        syscalls::SYSCALL_DECIMAL_ADD,
        syscalls::SYSCALL_DECIMAL_MUL,
        syscalls::SYSCALL_DECIMAL_DIV_EXACT,
    ] {
        let encoded = encoding::wide::encode_syscallx(syscall).to_le_bytes();
        assert!(
            code.windows(encoded.len()).any(|window| window == encoded),
            "missing extended decimal syscall {syscall:#x}"
        );
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn every_typed_query_page_compiles_with_a_structural_public_schema() {
    use ivm_abi::entrypoint::{EntrypointValueTypeNodeV1 as Node, EntrypointValueTypeV1};

    let source = include_str!("compiler/test_sources/183_every_typed_query_page_c.ko");
    let artifact = Compiler::new()
        .compile_source(source)
        .expect("compile every typed query-page projection");
    let parsed = ProgramMetadata::parse(&artifact).expect("parse typed query-page metadata");
    let interface = parsed
        .contract_interface
        .as_ref()
        .expect("typed query-page interface");
    assert_eq!(interface.entrypoints.len(), 5);

    let mut encoded_schemas = HashSet::new();
    for (entrypoint_name, view_name) in [
        ("accounts", "AccountView"),
        ("assets", "AssetView"),
        ("asset_definitions", "AssetDefinitionView"),
        ("domains", "DomainView"),
        ("nfts", "NftView"),
    ] {
        let entrypoint = interface
            .entrypoints
            .iter()
            .find(|entrypoint| entrypoint.name == entrypoint_name)
            .unwrap_or_else(|| panic!("missing {entrypoint_name} descriptor"));
        let expected_return_type = format!("QueryPage<{view_name}>");
        assert_eq!(
            entrypoint.return_type.as_deref(),
            Some(expected_return_type.as_str())
        );
        let schema = entrypoint
            .return_schema
            .as_ref()
            .unwrap_or_else(|| panic!("missing {entrypoint_name} return schema"));
        let [
            Node::Struct(page),
            Node::List(items),
            Node::Struct(view),
            ..,
        ] = schema.nodes.as_slice()
        else {
            panic!("unexpected {entrypoint_name} schema: {schema:?}");
        };
        assert_eq!(page.name, "QueryPage");
        assert_eq!(page.fields, ["items", "next_offset"]);
        assert_eq!(items.capacity, 64);
        assert_eq!(view.name, view_name);
        assert!(matches!(
            schema
                .nodes
                .as_slice()
                .get(schema.nodes.len().saturating_sub(2)..),
            Some([
                Node::Option,
                Node::Leaf(ivm_abi::entrypoint::EntrypointValueKindV1::Int)
            ])
        ));
        assert!(schema.validate());
        assert_eq!(schema.word_count(), Some(2));
        assert_eq!(
            schema.canonical_type_name().as_deref(),
            Some(expected_return_type.as_str()),
            "artifact verification must see the same structural type name"
        );

        let encoded = norito::to_bytes(schema).expect("encode embedded query-page schema");
        let decoded: EntrypointValueTypeV1 =
            norito::decode_from_bytes(&encoded).expect("decode embedded query-page schema");
        assert_eq!(&decoded, schema);
        assert!(
            encoded_schemas.insert(encoded),
            "{view_name} must retain a distinct structural specialization"
        );
    }
    assert_eq!(encoded_schemas.len(), 5);

    let syscall = encoding::wide::encode_syscallx(syscalls::SYSCALL_CORE_QUERY_PAGE);
    assert_eq!(
        artifact[parsed.code_offset..]
            .chunks_exact(4)
            .map(|word| u32::from_le_bytes(word.try_into().expect("instruction word")))
            .filter(|word| *word == syscall)
            .count(),
        5,
        "each page entrypoint must lower to exactly one core-query host call"
    );
}

#[test]
fn ordinary_struct_entrypoint_names_come_from_the_exact_abi_schema() {
    let source = include_str!("compiler/test_sources/184_ordinary_struct_entrypoi.ko");
    let artifact = Compiler::new()
        .compile_source(source)
        .expect("compile ordinary user-struct entrypoint");
    let parsed = ProgramMetadata::parse(&artifact)
        .expect("admission metadata must parse the compiler-produced artifact");
    let interface = parsed
        .contract_interface
        .as_ref()
        .expect("embedded contract interface");
    let entrypoint = interface
        .entrypoints
        .iter()
        .find(|entrypoint| entrypoint.name == "echo")
        .expect("echo entrypoint descriptor");
    let argument_schema = entrypoint
        .argument_schema
        .as_ref()
        .expect("ordinary struct argument schema");
    let field_schema = &argument_schema
        .fields
        .first()
        .expect("one argument-schema field")
        .ty;
    let parameter_type = field_schema
        .canonical_type_name()
        .expect("ordinary struct parameter canonical ABI name");
    assert_eq!(parameter_type, "struct Pair");
    assert_eq!(
        entrypoint
            .params
            .first()
            .expect("one entrypoint parameter")
            .type_name,
        parameter_type
    );

    let return_schema = entrypoint
        .return_schema
        .as_ref()
        .expect("ordinary struct return schema");
    let return_type = return_schema
        .canonical_type_name()
        .expect("ordinary struct return canonical ABI name");
    assert_eq!(return_type, "struct Pair");
    assert_eq!(
        entrypoint.return_type.as_deref(),
        Some(return_type.as_str())
    );
}

#[test]
fn quantity_div_round_uses_one_extended_nominal_syscall() {
    let source = include_str!("compiler/test_sources/185_quantity_div_round_uses_.ko");
    let code = Compiler::new()
        .compile_source(source)
        .expect("compile rounded quantity division");
    let encoded =
        encoding::wide::encode_syscallx(syscalls::SYSCALL_QUANTITY_DIV_DECIMAL_ROUND).to_le_bytes();
    assert_eq!(
        code.windows(encoded.len())
            .filter(|window| *window == encoded)
            .count(),
        1,
        "dynamic rounded division must lower to one extended quantity syscall"
    );
}

#[test]
fn manifest_state_descriptors_use_canonical_type_names() {
    let src = r#"
        seiyaku Demo {
            state int Counter;
            state StateMap<Name, int> Prices;
            state Option<int> MaybeCounter;
            state Result<bool, string> Outcome;

            hajimari() {
                Counter = 0;
                MaybeCounter = Option::none;
                Outcome = Result::err("not ready");
            }

            view fn get_counter() -> int {
                return Counter;
            }
        }
        "#;

    let (_code, manifest) = Compiler::new()
        .compile_source_with_manifest(src)
        .expect("compile state schema");
    let states = manifest.states.expect("state schema");
    assert!(
        states
            .iter()
            .any(|state| state.name == "Counter" && state.type_name == "int")
    );
    assert!(
        states
            .iter()
            .any(|state| state.name == "Prices" && state.type_name == "StateMap<Name, int>")
    );
    assert!(
        states
            .iter()
            .any(|state| { state.name == "MaybeCounter" && state.type_name == "Option<int>" })
    );
    assert!(
        states
            .iter()
            .any(|state| { state.name == "Outcome" && state.type_name == "Result<bool, string>" })
    );
}

fn wide_durable_state_source(field_count: usize, use_state: bool) -> String {
    let mut source = String::from("seiyaku RuntimeSchemaBoundary {\nstruct Wide {\n");
    for index in 0..field_count {
        source.push_str(&format!("int field_{index};\n"));
    }
    if use_state {
        source.push_str("}\nstate Wide value;\n");
        source.push_str("hajimari() {\nvalue = Wide {\n");
        for index in 0..field_count {
            source.push_str(&format!("field_{index}: 0,\n"));
        }
        source.push_str("};\n}\n");
    } else {
        // StateMap storage has no scalar initialization obligation, so it
        // isolates descriptor validation even when the declared map is
        // otherwise unused by executable code.
        source.push_str("}\nstate StateMap<Name, Wide> value;\n");
    }
    source.push_str("view fn inspect() {}\n");
    source.push_str("}\n");
    source
}

#[test]
fn compiler_enforces_the_exact_runtime_state_schema_node_limit() {
    Compiler::new()
        .compile_source(&wide_durable_state_source(
            ivm_abi::state_value::MAX_STATE_VALUE_NODES - 1,
            false,
        ))
        .expect("one struct plus 255 leaves is exactly 256 runtime schema nodes");

    let error = Compiler::new()
        .compile_source(&wide_durable_state_source(
            ivm_abi::state_value::MAX_STATE_VALUE_NODES,
            false,
        ))
        .expect_err("compiler must not emit a 257-node CNTR durable-state schema");
    assert!(
            error.contains(
                "state `value` exceeds the exact V1 runtime StateValueSchema limit of 256 nodes or levels and 65536 encoded bytes"
            ),
            "unexpected compiler error: {error}"
        );
}

#[test]
fn used_state_reports_the_exact_runtime_schema_limit_before_lowering() {
    let error = Compiler::new()
        .compile_source(&wide_durable_state_source(
            ivm_abi::state_value::MAX_STATE_VALUE_NODES,
            true,
        ))
        .expect_err("a used 257-node state schema must fail before IR lowering");
    assert!(
            error.contains(
                "state `value` exceeds the exact V1 runtime StateValueSchema limit of 256 nodes or levels and 65536 encoded bytes"
            ),
            "unexpected compiler error: {error}"
        );
    assert!(
        !error.contains("durable state value is not encodable"),
        "the generic lowering error must not hide the exact CNTR limit: {error}"
    );
}

#[test]
fn lowering_time_abi_schemas_ignore_ambient_norito_flags() {
    let source = include_str!("compiler/test_sources/186_lowering_time_abi_schema.ko");
    let canonical = {
        let _ambient = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        Compiler::new()
            .compile_source(source)
            .expect("compile with default canonical Norito flags")
    };
    let alternate = {
        let alternate_flags =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        Compiler::new()
            .compile_source(source)
            .expect("compile independently of ambient Norito flags")
    };
    assert_eq!(
        alternate, canonical,
        "ambient Norito flags must not change a deployable artifact"
    );

    let parsed = ProgramMetadata::parse(&canonical).expect("parse canonical artifact");
    let literals = parsed.literal_section.expect("schema literal table");
    let mut norito_payloads = Vec::new();
    for index in 0..literals.count {
        let descriptor_start = index
            .checked_mul(8)
            .and_then(|offset| literals.entries_start.checked_add(offset))
            .expect("literal descriptor offset");
        let descriptor_end = descriptor_start
            .checked_add(8)
            .expect("literal descriptor range");
        let descriptor = u64::from_le_bytes(
            canonical
                .get(descriptor_start..descriptor_end)
                .expect("literal descriptor inside artifact")
                .try_into()
                .expect("literal descriptor"),
        );
        let (kind, relative_offset) = crate::metadata::decode_literal_descriptor(descriptor)
            .expect("decode literal descriptor");
        if kind != crate::metadata::LiteralKindV1::PointerTlv {
            continue;
        }
        let start = literals
            .start
            .checked_add(usize::try_from(relative_offset).expect("literal offset fits usize"))
            .expect("literal start offset");
        assert!(
            (literals.data_start..literals.data_end).contains(&start),
            "literal start must be inside the validated data range"
        );
        let header_end = start.checked_add(7).expect("pointer TLV header range");
        let header = canonical
            .get(start..header_end)
            .expect("pointer TLV header inside artifact");
        let pointer_type = u16::from_be_bytes(
            header
                .get(..2)
                .expect("pointer type id bytes")
                .try_into()
                .expect("pointer type id"),
        );
        if pointer_type != PointerType::NoritoBytes as u16 {
            continue;
        }
        let payload_len = usize::try_from(u32::from_be_bytes(
            header
                .get(3..7)
                .expect("pointer payload length bytes")
                .try_into()
                .expect("pointer payload length"),
        ))
        .expect("pointer payload length fits usize");
        let payload_end = header_end
            .checked_add(payload_len)
            .expect("pointer payload range");
        let envelope_end = payload_end
            .checked_add(iroha_crypto::Hash::LENGTH)
            .expect("pointer hash range");
        assert!(
            envelope_end <= literals.data_end,
            "pointer TLV must fit the validated literal-data range"
        );
        norito_payloads.push(
            canonical
                .get(header_end..payload_end)
                .expect("pointer payload inside artifact"),
        );
    }

    assert!(norito_payloads.iter().any(|payload| {
        ivm_abi::codec::decode_canonical_norito::<ivm_abi::state_value::StateValueSchemaV1>(payload)
            .is_ok()
    }));
    assert!(norito_payloads.iter().any(|payload| {
        ivm_abi::codec::decode_canonical_norito::<ivm_abi::entrypoint::EntrypointArgumentSchemaV1>(
            payload,
        )
        .is_ok()
    }));
    assert!(norito_payloads.iter().any(|payload| {
        ivm_abi::codec::decode_canonical_norito::<ivm_abi::json::JsonConstructionSchemaV1>(payload)
            .is_ok()
    }));
}

#[test]
fn contract_identity_is_preserved_in_artifact_and_manifest() {
    let source = r#"
        seiyaku Treasury {
            kotoage fn sweep() authorize("TreasuryOperator") {}
        }
        "#;

    let (artifact, manifest) = Compiler::new()
        .compile_source_with_manifest(source)
        .expect("compile named seiyaku");
    let interface = ProgramMetadata::parse(&artifact)
        .expect("parse contract artifact")
        .contract_interface
        .expect("embedded contract interface");

    assert_eq!(interface.seiyaku_name, "Treasury");
    assert_eq!(manifest.seiyaku_name.as_deref(), Some("Treasury"));
}

#[test]
fn user_facing_type_first_counter_example_compiles_as_a_complete_contract() {
    let source = include_str!("compiler/test_sources/187_user_facing_type_first_c.ko");

    let (artifact, manifest) = Compiler::new()
        .compile_source_with_manifest(source)
        .expect("compile the normative type-first Counter example");
    let interface = ProgramMetadata::parse(&artifact)
        .expect("parse Counter artifact")
        .contract_interface
        .expect("Counter embeds its contract interface");

    assert_eq!(interface.seiyaku_name, "Counter");
    assert!(
        interface
            .states
            .iter()
            .any(|state| { state.name == "value" && state.ty == EmbeddedStateType::Int })
    );
    let increment = interface
        .entrypoints
        .iter()
        .find(|entrypoint| entrypoint.name == "increment")
        .expect("authorized increment entrypoint");
    assert_eq!(increment.permission.as_deref(), Some("CanIncrement"));
    assert!(
        interface
            .entrypoints
            .iter()
            .any(|entrypoint| entrypoint.name == "hajimari")
    );
    assert!(
        interface
            .entrypoints
            .iter()
            .any(|entrypoint| entrypoint.name == "current")
    );
    assert_eq!(manifest.seiyaku_name.as_deref(), Some("Counter"));
    assert!(manifest.abi_hash.is_some());
}

#[test]
fn leaf_identity_emits_no_frame_or_stack_traffic() {
    let source = r#"
        seiyaku LeafOptimization {
            fn identity(int value) -> int {
                return value;
            }

            view fn exposed(int value) -> int {
                return identity(value);
            }
        }
        "#;

    let (artifact, _manifest, report) = Compiler::new()
        .compile_source_with_manifest_and_report(source)
        .expect("compile leaf optimization fixture");
    let identity = report
        .budget_report
        .iter()
        .find(|entry| entry.function_name == "identity")
        .expect("identity budget report");
    assert_eq!(identity.frame_bytes, 0);
    assert_eq!(
        identity.bytecode_words, 1,
        "precoloured identity should contain only its register return"
    );

    let metadata = ProgramMetadata::parse(&artifact).expect("parse leaf artifact");
    let start = metadata.code_offset + identity.pc_start as usize;
    let end = metadata.code_offset + identity.pc_end as usize;
    let word = u32::from_le_bytes(
        artifact[start..end]
            .try_into()
            .expect("identity is exactly one instruction"),
    );
    assert_eq!(
        instruction::wide::opcode(word),
        instruction::wide::control::JALR
    );
}

#[test]
fn call_local_values_avoid_callee_save_and_spill_stack_traffic() {
    let source = r#"
        seiyaku CallAwareCodegen {
            fn swap(bool left, bool right) -> (bool, bool) {
                return (right, left);
            }

            fn relay(bool value) -> bool {
                return value;
            }

            view fn run() -> bool {
                let pair = swap(left: false, right: true);
                let checked = pair.0 && !pair.1;
                return relay(checked);
            }
        }
        "#;

    let (artifact, _manifest, report) = Compiler::new()
        .compile_source_with_manifest_and_report(source)
        .expect("compile call-aware allocation fixture");
    assert_eq!(
        artifact,
        Compiler::new()
            .compile_source(source)
            .expect("repeat call-aware allocation fixture"),
        "call-aware allocation and ABI shuffles must be deterministic"
    );
    let implementation = report
        .budget_report
        .iter()
        .find(|entry| entry.function_name == "run")
        .expect("run implementation budget report");
    assert_eq!(
        implementation.frame_bytes, 16,
        "a nested-call leaf needs only its aligned return-address frame"
    );

    let metadata = ProgramMetadata::parse(&artifact).expect("parse call-aware artifact");
    let words = artifact[metadata.code_offset + implementation.pc_start as usize
        ..metadata.code_offset + implementation.pc_end as usize]
        .chunks_exact(4)
        .map(|word| u32::from_le_bytes(word.try_into().expect("instruction word")))
        .collect::<Vec<_>>();
    let loads = words
        .iter()
        .filter(|word| instruction::wide::opcode(**word) == instruction::wide::memory::LOAD64)
        .count();
    let stores = words
        .iter()
        .filter(|word| instruction::wide::opcode(**word) == instruction::wide::memory::STORE64)
        .count();
    assert_eq!((loads, stores), (1, 1), "{words:08x?}");
}

#[test]
fn whole_program_dce_removes_unused_private_code_and_extra_dispatch_wrappers() {
    let source = r#"
        seiyaku WholeProgramDce {
            fn helper(int value) -> int {
                return value;
            }

            fn unused() -> int {
                return 777;
            }

            view fn exposed(int value) -> int {
                return helper(value);
            }
        }
        "#;

    let (artifact, _manifest, report) = Compiler::new()
        .compile_source_with_manifest_and_report(source)
        .expect("compile whole-program DCE fixture");
    assert!(
        report
            .budget_report
            .iter()
            .all(|function| function.function_name != "unused"),
        "an unreachable private function must have no emitted bytecode"
    );
    assert!(
        report
            .budget_report
            .iter()
            .any(|function| { function.function_name == "helper" })
    );
    assert!(
        report
            .budget_report
            .iter()
            .any(|function| { function.function_name == "exposed" })
    );
    assert!(
        report
            .budget_report
            .iter()
            .any(|function| { function.function_name == "__entrypoint_impl__exposed" })
    );

    let metadata = ProgramMetadata::parse(&artifact).expect("parse DCE artifact");
    let entrypoint_count = metadata
        .contract_interface
        .as_ref()
        .expect("embedded interface")
        .entrypoints
        .len();
    assert_eq!(entrypoint_count, 1);
    let function_words = report
        .budget_report
        .iter()
        .map(|function| usize::try_from(function.bytecode_words).expect("word count fits usize"))
        .sum::<usize>();
    let emitted_words = artifact[metadata.code_offset..].len() / 4;
    assert_eq!(
        emitted_words,
        1 + function_words + 2 * entrypoint_count,
        "code must contain only PC-zero HALT, reachable function bodies, and one call/HALT dispatch wrapper per public entrypoint"
    );
}

#[test]
fn whole_program_dce_preserves_lifecycle_trigger_helpers_and_cntr_targets() {
    let source = r#"
        seiyaku LifecycleReachability {
            state int Counter;

            fn initialize() {
                Counter = 0;
            }

            fn improve() {
                Counter = Counter + 1;
            }

            fn handle_trigger() {
                Counter = Counter + 1;
            }

            fn orphan() {
                Counter = 777;
            }

            hajimari() {
                initialize();
            }

            kaizen() {
                improve();
            }

            kotoage fn run() authorize("Entry") {
                handle_trigger();
            }

            trigger wake -> run {
                on time pre_commit;
            }

            view fn inspect() -> int {
                return Counter;
            }
        }
        "#;

    let (artifact, _manifest, report) = Compiler::new()
        .compile_source_with_manifest_and_report(source)
        .expect("compile lifecycle reachability fixture");
    let emitted = report
        .budget_report
        .iter()
        .map(|function| function.function_name.as_str())
        .collect::<BTreeSet<_>>();
    assert!(
        [
            "initialize",
            "improve",
            "handle_trigger",
            "hajimari",
            "kaizen",
            "run",
            "inspect",
        ]
        .into_iter()
        .all(|name| emitted.contains(name)),
        "every helper reachable from a public or lifecycle root must remain: {emitted:?}"
    );
    assert!(
        !emitted.contains("orphan"),
        "a private function outside the executable graph must be removed"
    );

    let metadata = ProgramMetadata::parse(&artifact).expect("parse lifecycle artifact");
    let interface = metadata
        .contract_interface
        .as_ref()
        .expect("embedded lifecycle interface");
    assert_eq!(interface.entrypoints.len(), 4);
    let run = interface
        .entrypoints
        .iter()
        .find(|entrypoint| entrypoint.name == "run")
        .expect("trigger callback entrypoint");
    assert_eq!(run.triggers.len(), 1);

    for entrypoint in &interface.entrypoints {
        let wrapper_pc = usize::try_from(entrypoint.entry_pc).expect("entry PC fits usize");
        let wrapper_start = metadata.code_offset + wrapper_pc;
        let call = u32::from_le_bytes(
            artifact[wrapper_start..wrapper_start + 4]
                .try_into()
                .expect("CNTR wrapper call word"),
        );
        assert_eq!(
            instruction::wide::opcode(call),
            instruction::wide::control::JAL,
            "small CNTR wrappers must call their retained body directly"
        );
        let (_, link_register, offset_words) = encoding::wide::decode_jump(call);
        assert_eq!(
            link_register, 1,
            "CNTR dispatch must preserve a return link"
        );
        let target = decoded_control_target(wrapper_pc, i64::from(offset_words))
            .expect("valid CNTR wrapper target");
        let body = report
            .budget_report
            .iter()
            .find(|function| function.function_name == entrypoint.name)
            .unwrap_or_else(|| {
                panic!(
                    "CNTR descriptor `{}` points at a removed function",
                    entrypoint.name
                )
            });
        assert_eq!(
            target,
            usize::try_from(body.pc_start).expect("function PC fits usize"),
            "CNTR descriptor `{}` must call its retained function body",
            entrypoint.name
        );
        let halt = u32::from_le_bytes(
            artifact[wrapper_start + 4..wrapper_start + 8]
                .try_into()
                .expect("CNTR wrapper halt word"),
        );
        assert_eq!(
            instruction::wide::opcode(halt),
            instruction::wide::control::HALT
        );
    }
}

#[test]
fn split_spill_cluster_reloads_once_and_reuses_a_real_register() {
    let source = r#"
        seiyaku SplitSpillCodegen {
            state int Counter;

            hajimari() { Counter = 0; }

            view fn reuse(
                int a0, int a1, int a2, int a3, int a4,
                int a5, int a6, int a7, int a8, int a9,
                int a10, int a11, int a12
            ) -> int {
                let observed = Counter;
                let drained = a1 + a2 + a3 + a4 + a5 + a6 + a7
                    + a8 + a9 + a10 + a11 + a12 + observed;
                let pair = a0 + a0;
                let triple = pair + a0;
                let quad = triple + a0;
                return drained + quad;
            }
        }
        "#;

    let parsed = crate::parser::parse(source).expect("parse split-spill fixture");
    let typed = crate::semantic::analyze(&parsed).expect("analyze split-spill fixture");
    let implementation_name = typed
        .items
        .iter()
        .find_map(|item| {
            let semantic::TypedItem::Function(function) = item;
            (function.name == "reuse").then(|| super::entrypoint_ir_symbol_name(function))
        })
        .expect("reuse typed function");
    let mut lowered = crate::ir::lower(&typed).expect("lower split-spill fixture");
    crate::regalloc::optimize_program(&mut lowered);
    let function = lowered
        .functions
        .iter()
        .find(|function| function.name == implementation_name)
        .expect("reuse implementation IR function");
    let a0 = function
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .find_map(|instruction| match instruction {
            ir::Instr::LoadVar { dest, name } if name == "a0" => Some(*dest),
            _ => None,
        })
        .expect("a0 parameter temporary");
    let plan = crate::regalloc::allocate_with_splitting(function);
    let split_stack_offset = *plan.stack.get(&a0).expect("a0 stack home");
    assert!(
        !crate::regalloc::has_internal_calls(function),
        "fixture spill offsets assume no return-address prefix"
    );
    let split_register = plan.first_split_register(a0).expect("a0 split register");

    let (artifact, _manifest, report) = Compiler::new()
        .compile_source_with_manifest_and_report(source)
        .expect("compile split-spill fixture");
    let second = Compiler::new()
        .compile_source(source)
        .expect("repeat split-spill compile");
    assert_eq!(
        artifact, second,
        "split code generation must be deterministic"
    );

    let metadata = ProgramMetadata::parse(&artifact).expect("parse split-spill artifact");
    let budget = report
        .budget_report
        .iter()
        .find(|entry| entry.function_name == implementation_name)
        .expect("reuse implementation budget report");
    let words = artifact[metadata.code_offset + budget.pc_start as usize
        ..metadata.code_offset + budget.pc_end as usize]
        .chunks_exact(4)
        .map(|word| u32::from_le_bytes(word.try_into().expect("instruction word")))
        .collect::<Vec<_>>();
    let split_register = split_register as u8;
    let split_reloads = words
        .iter()
        .enumerate()
        .filter_map(|(index, word)| {
            let (opcode, destination, base, offset) = encoding::wide::decode_mem(*word);
            (opcode == instruction::wide::memory::LOAD64
                && destination == split_register
                && base == crate::regalloc::SP_REG as u8
                && i64::from(offset) == split_stack_offset as i64)
                .then_some(index)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        split_reloads.len(),
        1,
        "the a0 stack home must be reloaded once for its split segment: {words:08x?}"
    );
    let reload = split_reloads[0];
    let arithmetic_uses = words[reload + 1..]
        .iter()
        .filter(|word| {
            if instruction::wide::opcode(**word) != instruction::wide::arithmetic::ADDI {
                return false;
            }
            let (_, _, source, immediate) = encoding::wide::decode_ri(**word);
            source == split_register && immediate == 0
        })
        .count();
    assert!(
        arithmetic_uses >= 3,
        "the split register must feed every clustered checked numeric syscall: {words:08x?}"
    );
}

#[test]
fn structured_branches_use_two_words_and_fuse_signed_comparisons() {
    let source = r#"
        seiyaku BranchOptimization {
            view fn choose(bool flag) -> int {
                if flag { return 1; } else { return 2; }
            }

            view fn ordered(int left, int right) -> int {
                if left < right { return 1; } else { return 0; }
            }

            view fn copied_length() -> int {
                let List<int, 4> values = [1, 2, 3];
                let List<int, 4> copied = [value for value in values];
                return copied.len();
            }
        }
        "#;

    let (artifact, _manifest, report) = Compiler::new()
        .compile_source_with_manifest_and_report(source)
        .expect("compile branch optimization fixture");
    let metadata = ProgramMetadata::parse(&artifact).expect("parse branch artifact");
    let function_words = |name: &str| {
        let implementation = if name == "copied_length" {
            name.to_owned()
        } else {
            format!("__entrypoint_impl__{name}")
        };
        let budget = report
            .budget_report
            .iter()
            .find(|entry| entry.function_name == implementation)
            .unwrap_or_else(|| panic!("missing budget for {name}"));
        artifact[metadata.code_offset + budget.pc_start as usize
            ..metadata.code_offset + budget.pc_end as usize]
            .chunks_exact(4)
            .map(|word| u32::from_le_bytes(word.try_into().expect("instruction word")))
            .collect::<Vec<_>>()
    };

    let choose = function_words("choose");
    let branch_index = choose
        .iter()
        .position(|word| {
            matches!(
                instruction::wide::opcode(*word),
                instruction::wide::control::BEQ | instruction::wide::control::BNE
            )
        })
        .unwrap_or_else(|| panic!("boolean branch; words={choose:08x?}"));
    assert_eq!(
        instruction::wide::imm8(choose[branch_index]),
        2,
        "the conditional must skip exactly one relaxed transfer"
    );
    assert!(matches!(
        instruction::wide::opcode(choose[branch_index + 1]),
        instruction::wide::control::JAL | instruction::wide::control::JMP
    ));

    let ordered = function_words("ordered");
    assert!(
        ordered.iter().any(|word| {
            instruction::wide::opcode(*word) == instruction::wide::system::SYSTEM
                && encoding::wide::decode_syscallx(*word) == syscalls::SYSCALL_INT_LT
        }),
        "adaptive int comparison must use the exact INT_LT syscall"
    );
    assert!(
        ordered.iter().all(|word| {
            !matches!(
                instruction::wide::opcode(*word),
                instruction::wide::control::BLT | instruction::wide::control::BGE
            ) && instruction::wide::opcode(*word) != instruction::wide::arithmetic::SLT
        }),
        "adaptive int pointers must never be compared by scalar signed opcodes"
    );

    let copied_length = function_words("copied_length");
    let fused_branches = copied_length
        .iter()
        .enumerate()
        .filter(|(_, word)| {
            matches!(
                instruction::wide::opcode(**word),
                instruction::wide::control::BLT | instruction::wide::control::BGE
            )
        })
        .collect::<Vec<_>>();
    assert!(
        !fused_branches.is_empty(),
        "the compiler-owned bounded List loop must branch directly on its scalar transport comparison: {copied_length:08x?}"
    );
    for (index, word) in fused_branches {
        assert_eq!(
            instruction::wide::imm8(*word),
            2,
            "the fused conditional must skip exactly one relaxed transfer"
        );
        assert!(matches!(
            copied_length
                .get(index + 1)
                .map(|word| instruction::wide::opcode(*word)),
            Some(instruction::wide::control::JAL | instruction::wide::control::JMP)
        ));
    }
    assert!(
        copied_length
            .iter()
            .all(|word| { instruction::wide::opcode(*word) != instruction::wide::arithmetic::SLT }),
        "the fused scalar comparison must not also materialize an SLT boolean: {copied_length:08x?}"
    );
}

#[test]
fn compact_branch_layout_splits_merge_heavy_and_backward_edges() {
    let branch = |label, then_bb, else_bb| ir::BasicBlock {
        label: ir::Label(label),
        instrs: Vec::new(),
        terminator: ir::Terminator::Branch {
            cond: ir::Temp(label),
            then_bb: ir::Label(then_bb),
            else_bb: ir::Label(else_bb),
        },
    };
    let terminal = |label| ir::BasicBlock {
        label: ir::Label(label),
        instrs: Vec::new(),
        terminator: ir::Terminator::Return(None),
    };
    let mut function = ir::Function {
        name: "compact".to_owned(),
        params: Vec::new(),
        blocks: vec![
            branch(0, 1, 2),
            branch(1, 3, 4),
            terminal(3),
            terminal(4),
            branch(2, 3, 4),
        ],
        entry: ir::Label(0),
        location: SourceLocation { line: 1, column: 1 },
    };

    super::layout_compact_branch_fallthrough(&mut function)
        .expect("merge-heavy graph has a compact fallthrough layout");
    assert_eq!(function.blocks[0].label, function.entry);
    assert!(
        function.blocks.iter().any(|block| {
            block.label == ir::Label(5) && block.terminator == ir::Terminator::Jump(ir::Label(3))
        }),
        "the late merge branch must receive one unique edge-split block: {function:?}"
    );
    for (index, block) in function.blocks.iter().enumerate() {
        let ir::Terminator::Branch {
            then_bb, else_bb, ..
        } = &block.terminator
        else {
            continue;
        };
        let next = function
            .blocks
            .get(index + 1)
            .expect("a conditional cannot terminate a compact layout")
            .label;
        assert!(next == *then_bb || next == *else_bb, "{function:?}");
    }

    let mut backward_only = ir::Function {
        name: "irreducible".to_owned(),
        params: Vec::new(),
        blocks: vec![
            ir::BasicBlock {
                label: ir::Label(0),
                instrs: Vec::new(),
                terminator: ir::Terminator::Jump(ir::Label(1)),
            },
            branch(1, 0, 0),
        ],
        entry: ir::Label(0),
        location: SourceLocation { line: 1, column: 1 },
    };
    super::layout_compact_branch_fallthrough(&mut backward_only)
        .expect("a backward-only conditional receives an edge-split block");
    assert_eq!(backward_only.blocks.len(), 3);
    let ir::Terminator::Branch { then_bb, .. } = &backward_only.blocks[1].terminator else {
        panic!("expected backward conditional: {backward_only:?}");
    };
    assert_eq!(*then_bb, backward_only.blocks[2].label);
    assert_eq!(
        backward_only.blocks[2].terminator,
        ir::Terminator::Jump(ir::Label(0))
    );
}

#[test]
fn valid_many_diamond_and_bounded_backedge_sources_keep_conditionals_two_words() {
    let mut source = String::from(
        r#"
            seiyaku CompactBranchStress {
                view fn many_diamonds(bool flag) -> int {
                    var total = 0;
            "#,
    );
    for value in 1..=64 {
        source.push_str(&format!(
            "if flag {{ total = total + {value}; }} else {{ total = total - {value}; }}\n"
        ));
    }
    source.push_str(
        r#"
                    return total;
                }

                view fn bounded_backedges(bool flag) -> int {
                    var total = 0;
                    for step in range(64) {
                        if flag && step == 32 { continue; }
                        if step == 63 { break; }
                        total = total + step;
                    }
                    return total;
                }
            }
            "#,
    );

    let (artifact, _manifest, report) = Compiler::new()
        .compile_source_with_manifest_and_report(&source)
        .expect("compile merge-heavy diamonds and bounded backedges");
    let metadata = ProgramMetadata::parse(&artifact).expect("parse branch stress artifact");
    for name in ["many_diamonds", "bounded_backedges"] {
        let implementation = format!("__entrypoint_impl__{name}");
        let budget = report
            .budget_report
            .iter()
            .find(|entry| entry.function_name == implementation)
            .unwrap_or_else(|| panic!("missing budget report for {name}"));
        let words = artifact[metadata.code_offset + budget.pc_start as usize
            ..metadata.code_offset + budget.pc_end as usize]
            .chunks_exact(4)
            .map(|word| u32::from_le_bytes(word.try_into().expect("instruction word")))
            .collect::<Vec<_>>();
        let mut conditional_count = 0;
        for (index, word) in words.iter().enumerate() {
            if !matches!(
                instruction::wide::opcode(*word),
                instruction::wide::control::BEQ
                    | instruction::wide::control::BNE
                    | instruction::wide::control::BLT
                    | instruction::wide::control::BGE
                    | instruction::wide::control::BLTU
                    | instruction::wide::control::BGEU
            ) {
                continue;
            }
            conditional_count += 1;
            assert_eq!(
                instruction::wide::imm8(*word),
                2,
                "{name} conditional must skip exactly one transfer: {words:08x?}"
            );
            assert!(matches!(
                words
                    .get(index + 1)
                    .map(|next| instruction::wide::opcode(*next)),
                Some(instruction::wide::control::JAL | instruction::wide::control::JMP)
            ));
        }
        assert!(conditional_count > 0, "{name} must retain conditional CFGs");
    }
}

#[test]
fn compile_report_excludes_dead_and_unreachable_instructions() {
    let source = r#"
        seiyaku DeadCodeOptimization {
            view fn answer() -> int {
                let int unused = 41;
                return 42;
                let int unreachable = 43;
            }
        }
        "#;

    let (artifact, _manifest, report) = Compiler::new()
        .compile_source_with_manifest_and_report(source)
        .expect("compile dead-code optimization fixture");
    let answer = report
        .budget_report
        .iter()
        .find(|entry| entry.function_name == "answer")
        .expect("answer budget report");
    assert_eq!(answer.frame_bytes, 0);
    let metadata = ProgramMetadata::parse(&artifact).expect("parse dead-code artifact");
    let words = artifact[metadata.code_offset + answer.pc_start as usize
        ..metadata.code_offset + answer.pc_end as usize]
        .chunks_exact(4)
        .map(|word| u32::from_le_bytes(word.try_into().expect("instruction word")))
        .collect::<Vec<_>>();
    assert_eq!(
        answer.bytecode_words, 2,
        "only the returned literal load and leaf return should remain; report={answer:?}; words={words:08x?}"
    );
}

#[test]
fn compile_report_sidecars_are_hash_bound_and_preserve_locations() {
    let source = r#"
        seiyaku SidecarFixture {
            view fn answer() -> int { return 42; }
        }
        "#;
    let (_artifact, _manifest, mut report) = Compiler::new()
        .compile_source_with_manifest_and_report(source)
        .expect("compile sidecar fixture");
    let source_file =
        crate::source::SourceFile::new(crate::source::SourceId(0), "contracts/sidecar.ko", source);
    let mut exact_segments = 0_usize;
    for entry in &mut report.source_map {
        entry.source.source_path = Some("contracts/sidecar.ko".to_owned());
        if entry.source.byte_start < entry.source.byte_end {
            exact_segments += 1;
            let start = usize::try_from(entry.source.byte_start).expect("source offset");
            let end = usize::try_from(entry.source.byte_end).expect("source offset");
            assert!(start < end && end <= source.len());
            assert!(source.is_char_boundary(start) && source.is_char_boundary(end));
            let expected = source_file.line_column(entry.source.byte_start);
            assert_eq!(entry.source.line, u32::try_from(expected.line).unwrap());
            assert_eq!(entry.source.column, u32::try_from(expected.column).unwrap());
        }
    }
    assert_eq!(
        exact_segments, 1,
        "source metadata is retained once per emitted function without MIR marker instructions"
    );
    for entry in &mut report.budget_report {
        entry.source.as_mut().expect("budget source").source_path =
            Some("contracts/sidecar.ko".to_owned());
    }

    let source_map = json::parse_value(
        &report
            .render_source_map_json()
            .expect("render source-map sidecar"),
    )
    .expect("parse source-map sidecar");
    let budget = json::parse_value(&report.render_budget_json().expect("render budget sidecar"))
        .expect("parse budget sidecar");

    assert_eq!(source_map["sidecar_version"].as_u64(), Some(1));
    assert_eq!(source_map["kind"].as_str(), Some("source-map"));
    assert_eq!(
        source_map["artifact_hash"].as_str(),
        Some(report.artifact_hash.to_string().as_str())
    );
    assert_eq!(
        source_map["entries"][0]["source_path"].as_str(),
        Some("contracts/sidecar.ko")
    );
    assert_eq!(budget["kind"].as_str(), Some("budget"));
    assert_eq!(
        budget["artifact_hash"].as_str(),
        Some(report.artifact_hash.to_string().as_str())
    );
    assert_eq!(
        budget["entries"][0]["source_path"].as_str(),
        Some("contracts/sidecar.ko")
    );
    assert!(budget["entries"][0]["line"].as_u64().is_some());
}

#[test]
fn legacy_source_facade_cannot_bypass_canonical_resolution_audits() {
    let source = r#"
                seiyaku NoBypass {
                    const int limit = 4;
                    view fn inspect(int limit) -> int { return limit; }
                }
                "#;
    let compiler = Compiler::new();
    let diagnostics = crate::session::CompilerSession::new(compiler.opts.clone())
        .build(crate::session::CompileRequest {
            source,
            source_name: None,
        })
        .expect_err("a parameter must not shadow a seiyaku constant");
    assert_eq!(diagnostics.diagnostics.len(), 1);
    let diagnostic = &diagnostics.diagnostics[0];
    assert_eq!(diagnostic.code, "E_LOCAL_SHADOWING");
    assert_eq!(
        diagnostic.phase,
        crate::diagnostic::DiagnosticPhase::Resolve
    );
    assert_eq!(
        diagnostic.message,
        "local binding `limit` shadows a const declaration"
    );

    let error = compiler
        .compile_source(source)
        .expect_err("a parameter must not shadow a seiyaku constant");
    assert_eq!(
        error,
        diagnostics.render_human(),
        "the convenience facade must preserve the canonical structured diagnostic"
    );
}
