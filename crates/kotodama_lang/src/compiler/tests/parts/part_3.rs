#[test]
fn account_id_canonical_literal_stays_static_without_alias_resolution() {
    let canonical = iroha_data_model::account::AccountId::new(
        "ed0120A98BAFB0663CE08D75EBD506FEC38A84E576A7C9B0897693ED4B04FD9EF2D18D"
            .parse()
            .expect("public key"),
    )
    .to_string();
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(&format!(
            r#"
seiyaku CompilerFixture {{
view fn account() -> AccountId {{ return AccountId::parse("{canonical}"); }}
}}
"#
        ))
        .expect("compile canonical account literal");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let resolve = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        ivm_abi::syscalls::SYSCALL_RESOLVE_ACCOUNT_ALIAS as u8,
    )
    .to_le_bytes();
    assert!(
        !bytes[parsed.code_offset..]
            .windows(resolve.len())
            .any(|window| window == resolve),
        "canonical AccountId literals must not emit alias resolution syscalls"
    );

    let static_tlv = super::encode_pointer_tlv_bytes(super::ir::DataRefKind::Account, &canonical)
        .expect("encode static AccountId tlv");
    assert!(
        bytes
            .windows(static_tlv.len())
            .any(|window| window == static_tlv),
        "canonical AccountId literals should be embedded as static TLVs"
    );
}

#[test]
fn account_id_invalid_alias_shaped_literal_compiles_for_runtime_resolution() {
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(include_str!(
            "../../test_sources/129_account_id_invalid_alias.ko"
        ))
        .expect("compile invalid alias-shaped literal");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let resolve = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        ivm_abi::syscalls::SYSCALL_RESOLVE_ACCOUNT_ALIAS as u8,
    )
    .to_le_bytes();
    assert!(
        bytes[parsed.code_offset..]
            .windows(resolve.len())
            .any(|window| window == resolve),
        "alias-shaped literals should defer validation to runtime resolution"
    );
}

#[test]
fn account_id_invalid_domain_qualified_alias_shaped_literal_compiles_for_runtime_resolution() {
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(include_str!(
            "../../test_sources/130_account_id_invalid_domai.ko"
        ))
        .expect("compile invalid domain-qualified alias-shaped literal");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    let resolve = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        ivm_abi::syscalls::SYSCALL_RESOLVE_ACCOUNT_ALIAS as u8,
    )
    .to_le_bytes();
    assert!(
        bytes[parsed.code_offset..]
            .windows(resolve.len())
            .any(|window| window == resolve),
        "invalid domain-qualified alias-shaped literals should defer validation to runtime resolution"
    );
}

#[test]
fn account_id_invalid_non_alias_literal_fails_compile_time_encoding() {
    let compiler = test_mode_compiler();
    let err = compiler
        .compile_source(include_str!(
            "../../test_sources/131_account_id_invalid_non_a.ko"
        ))
        .expect_err("invalid non-alias account literal should fail compile-time encoding");
    assert!(
        err.contains("invalid AccountId literal"),
        "expected AccountId literal error, got: {err}"
    );
    assert!(
        err.contains("merchant"),
        "expected failing literal in error, got: {err}"
    );
}

#[test]
fn detect_vector_usage_includes_vector_gated_crypto_ops() {
    let ops = [
        instruction::wide::crypto::SHA256BLOCK,
        instruction::wide::crypto::AESENC,
        instruction::wide::crypto::AESDEC,
    ];
    for op in ops {
        let word = encoding::wide::encode_rr(op, 0, 0, 0);
        let code = word.to_le_bytes();
        assert!(
            super::detect_vector_usage(&code),
            "expected vector usage for opcode {op:#04x}"
        );
    }
}

#[test]
fn detect_zk_usage_includes_zk_ops() {
    let ops = [
        instruction::wide::zk::ASSERT,
        instruction::wide::zk::ASSERT_EQ,
        instruction::wide::zk::FADD,
    ];
    for op in ops {
        let word = encoding::wide::encode_rr(op, 0, 0, 0);
        let code = word.to_le_bytes();
        assert!(
            super::detect_zk_usage(&code),
            "expected zk usage for opcode {op:#04x}"
        );
    }
}

#[test]
fn require_exports_stable_error_code_and_uses_contract_abort_syscall() {
    let src = include_str!("../../test_sources/132_require_exports_stable_e.ko");
    let compiler = test_mode_compiler();
    let output = compiler
        .compile_source_output(src, None)
        .expect("compile require");
    let bytes = output.artifact;
    let manifest = output.manifest;
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    assert_eq!(
        parsed.metadata.mode & crate::metadata::mode::ZK,
        0,
        "require should not enable ZK mode"
    );
    assert!(
        parsed.contract_interface.is_none(),
        "local test harness must keep its interface in the sidecar"
    );
    let sidecar_codes = output.contract_interface.error_codes.as_slice();
    let manifest_codes = manifest
        .error_codes
        .as_deref()
        .expect("manifest error codes");
    for codes in [sidecar_codes, manifest_codes] {
        assert_eq!(codes.len(), 1);
        assert_eq!(codes[0].namespace, "PaymentError");
        assert_eq!(codes[0].name, "Unauthorized");
        assert_eq!(codes[0].code, 1001);
    }

    let mut found_abort = false;
    let mut found_zk_assert = false;
    for chunk in bytes[parsed.code_offset..].chunks_exact(4) {
        let word = u32::from_le_bytes(<[u8; 4]>::try_from(chunk).unwrap());
        let op = instruction::wide::opcode(word);
        if op == instruction::wide::system::SCALL {
            let (_op, imm8) = encoding::wide::decode_sys(word);
            if imm8 == crate::syscalls::SYSCALL_CONTRACT_ABORT as u8 {
                found_abort = true;
            }
        }
        if op == instruction::wide::zk::ASSERT || op == instruction::wide::zk::ASSERT_EQ {
            found_zk_assert = true;
        }
    }
    assert!(
        found_abort,
        "expected CONTRACT_ABORT syscall in compiled require"
    );
    assert!(
        !found_zk_assert,
        "require should not emit ZK ASSERT/ASSERT_EQ opcodes"
    );
}

fn assert_test_assertion_uses_abort(source: &str, assertion_name: &str) {
    let compiler = test_mode_compiler();
    let bytes = compiler
        .compile_source(source)
        .unwrap_or_else(|error| panic!("compile {assertion_name}: {error}"));
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    assert_eq!(
        parsed.metadata.mode & crate::metadata::mode::ZK,
        0,
        "{assertion_name} should not enable ZK mode"
    );

    let mut found_abort = false;
    let mut found_zk_assert = false;
    for chunk in bytes[parsed.code_offset..].chunks_exact(4) {
        let word = u32::from_le_bytes(<[u8; 4]>::try_from(chunk).unwrap());
        let op = instruction::wide::opcode(word);
        if op == instruction::wide::system::SCALL {
            let (_op, imm8) = encoding::wide::decode_sys(word);
            if imm8 == crate::syscalls::SYSCALL_ABORT as u8 {
                found_abort = true;
            }
        }
        if op == instruction::wide::zk::ASSERT || op == instruction::wide::zk::ASSERT_EQ {
            found_zk_assert = true;
        }
    }
    assert!(
        found_abort,
        "expected ABORT syscall in compiled {assertion_name}"
    );
    assert!(
        !found_zk_assert,
        "{assertion_name} should not emit ZK ASSERT/ASSERT_EQ opcodes"
    );
}

#[test]
fn assert_compiles_without_zk_mode_and_uses_abort_syscall() {
    assert_test_assertion_uses_abort(
        include_str!("../../test_sources/133_assert_compiles_without_.ko"),
        "assert",
    );
}

#[test]
fn assert_eq_compiles_without_zk_mode_and_uses_abort_syscall() {
    assert_test_assertion_uses_abort(
        include_str!("../../test_sources/134_assert_eq_compiles_witho.ko"),
        "assert_eq",
    );
}

#[test]
fn source_meta_cannot_override_build_configuration() {
    let src = include_str!("../../test_sources/135_source_meta_cannot_overr.ko");
    let compiler = Compiler::new();
    let err = compiler
        .compile_source(src)
        .expect_err("source policy must be rejected");
    assert!(err.contains("source-level `meta { ... }` is not supported"));
}

#[test]
fn production_rejects_test_only_assertions() {
    for assertion in [
        "test::assert(true);",
        "test::assert_eq(actual: 1, expected: 1);",
    ] {
        let source =
            format!("seiyaku Test {{ kotoage fn main() authorize(\"Entry\") {{ {assertion} }} }}");
        let error = Compiler::new()
            .compile_source(&source)
            .expect_err("production assertion must be rejected");
        assert!(
            error.contains("E_TEST_ONLY_PRODUCTION")
                && error.contains("explicit compiler test mode"),
            "unexpected error for `{assertion}`: {error}"
        );
        test_mode_compiler()
            .compile_source(&source)
            .expect("test mode should enable assertion builtins");
    }
}

#[test]
fn vector_length_is_compiler_owned() {
    for expression in ["runtime::set_vector_length(8)", "setvl(8)"] {
        let src = format!(
            r#"seiyaku Test {{
  kotoage fn main() authorize("Entry") {{ {expression}; }}
}}"#
        );
        let error = Compiler::new()
            .compile_source(&src)
            .expect_err("source must not select vector metadata");
        assert!(
            error.contains("unknown function or builtin") || error.contains("compiler-internal"),
            "unexpected vector-control error: {error}"
        );
    }
}

#[test]
fn manifest_access_set_hints_from_state_only_contract() {
    let src = include_str!("../../test_sources/136_manifest_access_set_hint.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    assert!(
        manifest.abi_hash.is_some(),
        "first-release manifests must bind the compiler-owned ABI hash"
    );
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    assert_eq!(hints.read_keys, vec![STATE_WILDCARD_KEY.to_string()]);
    assert_eq!(hints.write_keys, vec![STATE_WILDCARD_KEY.to_string()]);
}

#[test]
fn zero_arg_public_entrypoint_retains_scalar_state_hints() {
    let src = include_str!("../../test_sources/137_zero_arg_public_entrypoi.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    assert_eq!(hints.read_keys, vec!["state:counter".to_string()]);
    assert_eq!(
        hints.write_keys,
        vec!["state:counter".to_string()],
        "the seiyaku-wide union must include the hajimari write"
    );

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let run = find_entrypoint(&entrypoints, "run");
    assert_eq!(run.read_keys, vec!["state:counter".to_string()]);
    assert!(run.write_keys.is_empty());
    assert_access_hints_complete(run);
}

#[test]
fn whole_program_dce_excludes_dead_private_dynamic_access_hints() {
    let src = include_str!("../../test_sources/138_whole_program_dce_exclud.ko");
    let (_bytes, manifest, report) = Compiler::new()
        .compile_source_with_manifest_and_report(src)
        .expect("compile reachable access hints");
    assert!(
        report
            .budget_report
            .iter()
            .all(|function| function.function_name != "dead_lookup")
    );
    let hints = manifest
        .access_set_hints
        .expect("reachable scalar state emits access hints");
    assert!(
        hints.dynamic_reads.is_empty(),
        "a dynamic read in removed private code must not constrain scheduler metadata: {hints:?}"
    );
}

#[test]
fn unreachable_scans_in_retained_functions_emit_no_dynamic_hints() {
    for body in [
        include_str!("../../test_sources/139_unreachable_scans_in_ret.ko"),
        include_str!("../../test_sources/140_unreachable_scans_in_ret.ko"),
        include_str!("../../test_sources/141_unreachable_scans_in_ret.ko"),
        include_str!("../../test_sources/142_unreachable_scans_in_ret.ko"),
    ] {
        let source = format!(
            r#"
seiyaku ReachableHintControlFlow {{
  state StateMap<int, int> Entries;

  view fn scan(bool flag) -> int {{
{body}
  }}
}}
"#
        );
        let (_bytes, manifest) = Compiler::new()
            .compile_source_with_manifest(&source)
            .expect("compile retained function with unreachable scan");
        assert!(
            manifest
                .access_set_hints
                .as_ref()
                .is_none_or(|hints| hints.dynamic_reads.is_empty()),
            "a scan with no reachable bytecode must not emit a dynamic hint"
        );
    }
}

#[test]
fn expression_nested_scans_retain_post_optimization_provenance() {
    let cases = [
        (
            include_str!("../../test_sources/143_expression_nested_scans_.ko"),
            ("state:Entries", "Name", "take", 3),
        ),
        (
            include_str!("../../test_sources/144_expression_nested_scans_.ko"),
            ("state:Entries", "int", "range", 2),
        ),
    ];

    for (source, expected) in cases {
        let (_artifact, manifest) = Compiler::new()
            .compile_source_with_manifest(source)
            .expect("compile expression-nested StateMap scan");
        let hints = manifest
            .access_set_hints
            .expect("reachable expression scan must emit access hints");
        let actual = hints
            .dynamic_reads
            .iter()
            .map(|hint| {
                (
                    hint.base_key.as_str(),
                    hint.key_type.as_str(),
                    hint.bound_kind.as_str(),
                    hint.max_keys,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(actual, vec![expected]);
    }
}

#[test]
fn optimized_ir_dynamic_provenance_must_match_the_emitted_state_schema() {
    use iroha_data_model::smart_contract::manifest::DynamicAccessHint;

    fn state_keys(hint: Option<DynamicAccessHint>) -> ir::Instr {
        ir::Instr::StateKeys {
            dest: ir::Temp(0),
            prefix: ir::Temp(1),
            offset: ir::Temp(2),
            limit: ir::Temp(3),
            dynamic_access_hint: hint,
        }
    }

    fn hint(key_type: &str) -> DynamicAccessHint {
        DynamicAccessHint {
            base_key: "state:Orders".to_owned(),
            key_type: key_type.to_owned(),
            bound_kind: "take".to_owned(),
            max_keys: 1,
        }
    }

    fn state(name: &str, ty: EmbeddedStateType) -> EmbeddedStateDescriptor {
        EmbeddedStateDescriptor {
            name: name.to_owned(),
            ty,
        }
    }

    let exact_hint = hint("int");
    let exact_states = [state(
        "Orders",
        EmbeddedStateType::StateMap {
            key: Box::new(EmbeddedStateType::Int),
            value: Box::new(EmbeddedStateType::Bool),
        },
    )];
    let (reads, writes) = collect_dynamic_access_hints(
        &[call_graph_function(
            "scan",
            vec![state_keys(Some(exact_hint.clone()))],
        )],
        &exact_states,
    )
    .expect("exact optimized-IR provenance must validate");
    assert_eq!(reads, vec![exact_hint]);
    assert!(writes.is_empty());

    let (reads, writes) = collect_dynamic_access_hints(
        &[call_graph_function(
            "direct_state_keys",
            vec![state_keys(None)],
        )],
        &[],
    )
    .expect("direct state::keys has no compiler-proven StateMap hint");
    assert!(reads.is_empty());
    assert!(writes.is_empty());

    for (states, expected) in [
        (Vec::new(), "does not name a declared top-level StateMap"),
        (
            vec![state("Orders", EmbeddedStateType::Int)],
            "does not name a declared top-level StateMap",
        ),
        (
            vec![state(
                "Orders",
                EmbeddedStateType::StateMap {
                    key: Box::new(EmbeddedStateType::Quantity),
                    value: Box::new(EmbeddedStateType::Bool),
                },
            )],
            "declared StateMap key type is `quantity`",
        ),
    ] {
        let error = collect_dynamic_access_hints(
            &[call_graph_function(
                "scan",
                vec![state_keys(Some(hint("int")))],
            )],
            &states,
        )
        .expect_err("unknown, scalar, or key-mismatched provenance must fail closed");
        assert!(error.starts_with("K3098:"), "{error}");
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn bounded_state_map_scans_emit_exact_dynamic_read_hints() {
    let src = include_str!("../../test_sources/145_bounded_state_map_scans_.ko");
    let (_bytes, manifest) = Compiler::new()
        .compile_source_with_manifest(src)
        .expect("compile bounded StateMap scans");
    let hints = manifest
        .access_set_hints
        .expect("bounded scans must emit access hints");
    let dynamic_reads = hints
        .dynamic_reads
        .iter()
        .map(|hint| {
            (
                hint.base_key.as_str(),
                hint.key_type.as_str(),
                hint.bound_kind.as_str(),
                hint.max_keys,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        dynamic_reads,
        vec![
            ("state:Names", "Name", "range", 4),
            ("state:Names", "Name", "take", 2),
            ("state:Names", "Name", "take", 5),
            ("state:Quantities", "quantity", "range", 1),
        ]
    );
    assert!(
        hints.dynamic_writes.is_empty(),
        "first-release scan hints never infer dynamic writes"
    );
}

#[test]
fn zero_length_state_map_scans_are_exact_bytecode_no_ops() {
    let baseline = include_str!("../../test_sources/146_zero_length_state_map_sc.ko");
    let (baseline_artifact, baseline_manifest) = Compiler::new()
        .compile_source_with_manifest(baseline)
        .expect("compile no-scan baseline");

    for iterator in ["Entries.take(0)", "Entries.range(3, 3)"] {
        let source = format!(
            r#"
seiyaku ZeroScanNoOp {{
  state StateMap<int, int> Entries;

  view fn scan() -> int {{
    var int total = 0;
    for (key, value) in {iterator} {{
      total = total + key + value;
    }}
    return total;
  }}
}}
"#
        );
        let (artifact, manifest) = Compiler::new()
            .compile_source_with_manifest(&source)
            .unwrap_or_else(|error| panic!("compile zero scan `{iterator}`: {error}"));
        assert_eq!(
            artifact, baseline_artifact,
            "{iterator} must emit no STATE_KEYS query, loop bytecode, gas work, or host access"
        );
        assert_eq!(manifest.code_hash, baseline_manifest.code_hash);
        assert!(
            manifest
                .access_set_hints
                .as_ref()
                .is_none_or(|hints| hints.dynamic_reads.is_empty()),
            "{iterator} must emit no dynamic-access hint"
        );
    }
}

#[test]
fn free_calls_cannot_forge_state_map_scan_provenance() {
    for iterator in ["take(Names, 2)", "range(Names, 0, 2)"] {
        let source = format!(
            r#"
seiyaku ExactScanProvenance {{
  state StateMap<Name, int> Names;

  view fn scan() -> int {{
    var int total = 0;
    for (name, value) in {iterator} {{
      total = total + value;
    }}
    return total;
  }}
}}
"#
        );
        let error = Compiler::new()
            .compile_source_with_manifest(&source)
            .expect_err("only postfix StateMap.take/range may provide scan provenance");
        assert!(
            error.contains(
                "StateMap iteration requires `.take(N)` or `.range(start, end)` with int literals"
            ),
            "{iterator}: {error}"
        );
    }
}

#[test]
fn entrypoint_hints_distinguish_dynamic_and_literal_state_map_paths() {
    let src = include_str!("../../test_sources/147_entrypoint_hints_disting.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    let literal_key = canonical_numeric_state_key("Foo", ir::DataRefKind::Int, "1");
    assert!(hints.read_keys.contains(&STATE_WILDCARD_KEY.to_string()));
    assert!(hints.read_keys.contains(&literal_key), "{hints:?}");
    assert!(hints.write_keys.is_empty());
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let read_dyn = find_entrypoint(&entrypoints, "read_dyn");
    let read_lit = find_entrypoint(&entrypoints, "read_lit");
    assert_eq!(read_dyn.read_keys, vec![STATE_WILDCARD_KEY.to_string()]);
    assert!(read_dyn.write_keys.is_empty());
    assert_eq!(read_dyn.access_hints_complete, Some(false));
    assert_eq!(
        read_dyn.access_hints_skipped,
        vec![HINT_SKIP_DYNAMIC_STATE_PATH.to_owned()]
    );
    assert_eq!(read_lit.read_keys, vec![literal_key]);
    assert!(read_lit.write_keys.is_empty());
    assert_access_hints_complete(read_lit);
}

#[test]
fn manifest_build_rejects_dynamic_state_iteration_bounds() {
    let src = include_str!("../../test_sources/148_manifest_build_rejects_d.ko");
    let error = Compiler::new()
        .compile_source_with_manifest(src)
        .expect_err("V1 build must reject nonliteral iteration bounds");
    assert!(error.contains("E_UNBOUNDED_ITERATION"), "{error}");
    assert!(
        error.contains("requires a non-negative int literal"),
        "{error}"
    );
}

#[test]
fn manifest_access_set_hints_preserve_state_wildcard_for_dynamic_state_path() {
    let src = include_str!("../../test_sources/149_manifest_access_set_hint.ko");
    let compiler = test_mode_compiler();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    assert_no_global_access_key(&hints.read_keys);
    assert_no_global_access_key(&hints.write_keys);
    assert!(hints.read_keys.iter().any(|key| key == STATE_WILDCARD_KEY));
    assert!(hints.write_keys.is_empty());
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let read = find_entrypoint(&entrypoints, "read");
    assert_no_global_access_key(&read.read_keys);
    assert_no_global_access_key(&read.write_keys);
    assert!(read.read_keys.iter().any(|key| key == STATE_WILDCARD_KEY));
    assert!(read.write_keys.is_empty());
    assert_eq!(read.access_hints_complete, Some(false));
    assert!(!read.access_hints_skipped.is_empty());
}

#[test]
fn manifest_compilation_rejects_raw_call_contract() {
    let src = include_str!("../../test_sources/150_manifest_compilation_rej.ko");
    let error = test_mode_compiler()
        .compile_source_with_manifest(src)
        .expect_err("raw contract-call bridge must be rejected before manifest generation");
    assert!(
        error.contains("K1001") || error.contains("unknown function or builtin"),
        "{error}"
    );
}

#[test]
fn compile_native_json_object_with_exact_int_and_pointer_values() {
    let src = include_str!("../../test_sources/151_compile_native_json_obje.ko");
    let compiler = Compiler::new();
    compiler
        .compile_source_with_manifest(src)
        .expect("compile json object builders");
}

#[test]
fn native_json_construction_emits_one_extended_build_syscall() {
    let source = include_str!("../../test_sources/152_native_json_construction.ko");
    let bytes = test_mode_compiler()
        .compile_source(source)
        .expect("compile native JSON construction");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse native JSON metadata");
    let words = instruction_words(&bytes[parsed.code_offset..]);
    assert_eq!(
        words
            .iter()
            .filter(|word| {
                instruction::wide::opcode(**word) == instruction::wide::system::SYSTEM
                    && encoding::wide::decode_syscallx(**word) == syscalls::SYSCALL_JSON_BUILD
            })
            .count(),
        1,
        "one native JSON expression must perform exactly one host build"
    );
    for retired in [
        syscalls::SYSCALL_JSON_OBJECT,
        syscalls::SYSCALL_JSON_SET_I64,
        syscalls::SYSCALL_JSON_SET_ACCOUNT_ID,
    ] {
        assert!(words.iter().all(|word| {
            instruction::wide::opcode(*word) != instruction::wide::system::SCALL
                || instruction::wide::imm8(*word) as u8 as u32 != retired
        }));
    }
}

#[test]
fn manifest_access_set_hints_include_create_trigger_from_json() {
    let src = include_str!("../../test_sources/153_manifest_access_set_hint.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    let expected = vec![
        "trigger.repetitions:t1".to_string(),
        "trigger:t1".to_string(),
    ];
    assert_eq!(hints.read_keys, expected);
    assert_eq!(hints.write_keys, expected);
}

#[test]
fn manifest_access_set_hints_include_nft_set_metadata_literal() {
    let src = include_str!("../../test_sources/154_manifest_access_set_hint.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    let nft_key = "nft:n0$wonderland.universal".to_string();
    let nft_detail = "nft.detail:n0$wonderland.universal:dpn_metadata".to_string();
    assert!(hints.read_keys.contains(&NFT_COARSE_KEY.to_string()));
    assert!(hints.write_keys.contains(&NFT_COARSE_KEY.to_string()));
    assert!(hints.read_keys.contains(&nft_key));
    assert!(hints.write_keys.contains(&nft_key));
    assert!(hints.read_keys.contains(&nft_detail));
    assert!(hints.write_keys.contains(&nft_detail));
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let main = find_entrypoint(&entrypoints, "main");
    assert_access_hints_complete(main);
}

fn assert_dynamic_nft_hints_are_complete(source: &str, entrypoint: &str) {
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(source)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    assert!(hints.read_keys.contains(&NFT_COARSE_KEY.to_string()));
    assert!(hints.write_keys.contains(&NFT_COARSE_KEY.to_string()));
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let entry = find_entrypoint(&entrypoints, entrypoint);
    assert_access_hints_complete(entry);
}

#[test]
fn manifest_access_set_hints_include_coarse_key_for_dynamic_nft_set_metadata() {
    assert_dynamic_nft_hints_are_complete(
        include_str!("../../test_sources/155_manifest_access_set_hint.ko"),
        "set_metadata",
    );
}

#[test]
fn manifest_access_set_hints_include_coarse_key_for_dynamic_nft_mint() {
    assert_dynamic_nft_hints_are_complete(
        include_str!("../../test_sources/156_manifest_access_set_hint.ko"),
        "mint",
    );
}

#[test]
fn manifest_access_set_hints_include_asset_registration_literals() {
    use iroha_data_model::asset::id::{AssetDefinitionId, AssetId};

    let asset_literal = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
    let asset_def = AssetDefinitionId::parse_address_literal(asset_literal).unwrap();
    let account = sample_account_id();
    let account_literal = account.to_string();
    let asset_id = AssetId::of(asset_def.clone(), account.clone());
    let src = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn main() authorize("AssetAdmin") {{
  ledger::asset::register(
    asset_definition: AssetDefinitionId::parse("{asset_literal}"),
    name: "ROSE",
    scale: 0,
    mintable: 1,
  );
  ledger::asset::create(
    asset_definition: AssetDefinitionId::parse("{asset_literal}"),
    name: "ROSE",
    scale: 1,
    owner: AccountId::parse("{account_literal}"),
    mintable: 1,
  );
}}

}}
"#
    );

    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    assert!(hints.read_keys.contains(&format!("asset_def:{asset_def}")));
    assert!(hints.write_keys.contains(&format!("asset_def:{asset_def}")));
    assert!(hints.read_keys.contains(&format!("asset:{asset_id}")));
    assert!(hints.write_keys.contains(&format!("asset:{asset_id}")));
    assert!(hints.read_keys.contains(&format!("account:{account}")));
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let main = find_entrypoint(&entrypoints, "main");
    assert_access_hints_complete(main);
}

#[test]
fn manifest_access_set_hints_include_authority_placeholders() {
    let asset_literal = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
    let src = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn main() authorize("AssetAdmin") {{
  ledger::asset::register(
    asset_definition: AssetDefinitionId::parse("{asset_literal}"),
    name: "ROSE",
    scale: 0,
    mintable: 1,
  );
  ledger::role::create(Name::parse("minter"), Json::parse("{{\"perms\":[\"mint_asset:{asset_literal}\"]}}"));
  ledger::role::grant(context::authority(), Name::parse("minter"));
  ledger::asset::mint(
    account: context::authority(),
    asset_definition: AssetDefinitionId::parse("{asset_literal}"),
    amount: 1,
  );
}}

}}
"#
    );

    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    assert!(hints.read_keys.contains(&AUTHORITY_ACCOUNT_KEY.to_owned()));
    assert!(hints.write_keys.contains(&AUTHORITY_ACCOUNT_KEY.to_owned()));
    assert!(
        hints
            .write_keys
            .contains(&"role.binding:$authority:minter".to_owned())
    );
    assert!(
        hints
            .read_keys
            .contains(&format!("asset:{asset_literal}:$authority"))
    );
    assert!(
        hints
            .write_keys
            .contains(&format!("asset:{asset_literal}:$authority"))
    );
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let main = find_entrypoint(&entrypoints, "main");
    assert_access_hints_complete(main);
}

#[test]
fn manifest_access_set_hints_propagate_context_authority_bindings() {
    let asset_literal = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
    let source = format!(
        r#"
seiyaku CompilerFixture {{

kotoage fn main() authorize("AssetAdmin") {{
  let caller = context::authority();
  let asset = AssetDefinitionId::parse("{asset_literal}");
  ledger::asset::transfer(
    source: caller,
    destination: caller,
    asset_definition: asset,
    amount: 1,
    dataspace: DataSpaceId::parse("0"),
  );
  ledger::account::set_detail(
    account: caller,
    key: Name::parse("status"),
    value: Json::parse("{{}}"),
  );
}}

}}
"#
    );

    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&source)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    let authority_asset = format!(
        "asset:{asset_literal}:$authority:dataspace:{}",
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL
    );
    let authority_detail = "account.detail:$authority:status".to_owned();

    assert!(hints.read_keys.contains(&AUTHORITY_ACCOUNT_KEY.to_owned()));
    assert!(hints.read_keys.contains(&authority_asset));
    assert!(hints.write_keys.contains(&authority_asset));
    assert!(hints.read_keys.contains(&authority_detail));
    assert!(hints.write_keys.contains(&authority_detail));
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let main = find_entrypoint(&entrypoints, "main");
    assert_access_hints_complete(main);
    assert!(main.read_keys.contains(&AUTHORITY_ACCOUNT_KEY.to_owned()));
    assert!(main.read_keys.contains(&authority_asset));
    assert!(main.write_keys.contains(&authority_asset));
    assert!(main.read_keys.contains(&authority_detail));
    assert!(main.write_keys.contains(&authority_detail));
}

#[test]
fn manifest_access_set_hints_include_inline_zk_vendor_payloads() {
    use iroha_data_model::{
        account::{AccountId, ParsedAccountId},
        asset::id::{AssetDefinitionId, AssetId},
    };

    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(include_str!("../../../samples/zk_vote_and_unshield.ko"))
        .expect("compile sample manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    let asset_def = AssetDefinitionId::parse_address_literal("6pEP9RjNoZ7beWkT3pLfKoM1dyfi")
        .expect("sample asset definition");
    let account = AccountId::parse_encoded("sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV")
        .map(ParsedAccountId::into_account_id)
        .expect("sample account");
    let asset = AssetId::of(asset_def.clone(), account.clone());

    assert!(
        hints
            .write_keys
            .contains(&"zk:election:election-1:ciphertexts".to_string())
    );
    assert!(
        hints
            .write_keys
            .contains(&"zk:election:election-1:nullifiers".to_string())
    );
    assert!(hints.write_keys.contains(&format!("zk_asset:{asset_def}")));
    assert!(hints.write_keys.contains(&format!("asset:{asset}")));
    assert!(
        hints
            .write_keys
            .contains(&format!("asset_def.detail:{asset_def}:zk.unshield.last"))
    );
    assert_conservative_ledger_read(&hints.read_keys, &hints.write_keys);

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let demo = find_entrypoint(&entrypoints, "demo");
    assert_eq!(demo.access_hints_complete, Some(false));
    assert_eq!(
        demo.access_hints_skipped,
        vec![HINT_SKIP_OPAQUE_ISI.to_owned()],
        "opaque proof envelopes require a conservative read wildcard even when the built instruction payloads are exact"
    );
}

#[test]
fn manifest_access_set_hints_include_transfer_domain_literal() {
    use iroha_data_model::domain::DomainId;

    let from_literal = sample_account_literal();
    let to = sample_account_id_alt();
    let to_literal = to.to_string();
    let domain: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let src = format!(
        "seiyaku CompilerFixture {{ kotoage fn main() authorize(\"Admin\") {{ ledger::domain::transfer(source: AccountId::parse(\"{from_literal}\"), domain: DomainId::parse(\"{domain}\"), destination: AccountId::parse(\"{to_literal}\")); }} }}"
    );

    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    assert!(hints.read_keys.contains(&format!("domain:{domain}")));
    assert!(hints.write_keys.contains(&format!("domain:{domain}")));
    assert!(hints.read_keys.contains(&format!("account:{to}")));

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let main = find_entrypoint(&entrypoints, "main");
    assert_access_hints_complete(main);
}

fn assert_alias_transfer_hints_are_complete(destination: &str) {
    let from_literal = sample_account_literal();
    let asset_literal = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
    let src = format!(
        r#"
seiyaku CompilerFixture {{
kotoage fn main() authorize("AssetAdmin") {{ ledger::asset::transfer(source: AccountId::parse("{from_literal}"), destination: {destination}, asset_definition: AssetDefinitionId::parse("{asset_literal}"), amount: 1, dataspace: DataSpaceId::parse("0")); }}
}}
"#
    );

    let compiler = test_mode_compiler();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    assert_no_global_access_key(&hints.read_keys);
    assert_no_global_access_key(&hints.write_keys);

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let main = find_entrypoint(&entrypoints, "main");
    assert_no_global_access_key(&main.read_keys);
    assert_no_global_access_key(&main.write_keys);
    assert_access_hints_complete(main);
}

#[test]
fn manifest_access_set_hints_conservatively_serialize_alias_shorthand_account_id() {
    assert_alias_transfer_hints_are_complete(r#"AccountId::parse("merchant@paynet")"#);
}

#[test]
fn manifest_access_set_hints_omit_global_wildcard_for_invalid_alias_shorthand_account_id_transfer()
{
    assert_alias_transfer_hints_are_complete(r#"AccountId::parse("merchant@")"#);
}

#[test]
fn manifest_access_set_hints_omit_global_wildcard_for_domain_qualified_alias_shorthand_account_id()
{
    assert_alias_transfer_hints_are_complete(r#"AccountId::parse("merchant@bank.paynet")"#);
}

#[test]
fn manifest_access_set_hints_omit_global_wildcard_for_invalid_domain_qualified_alias_shorthand_account_id_transfer()
 {
    assert_alias_transfer_hints_are_complete(r#"AccountId::parse("merchant@bank.")"#);
}

#[test]
fn manifest_access_set_hints_omit_global_wildcard_for_resolve_account_alias_builtin_transfer() {
    assert_alias_transfer_hints_are_complete(
        r#"ledger::account::resolve_alias("merchant@paynet")"#,
    );
}

#[test]
fn manifest_access_set_hints_omit_global_wildcard_for_invalid_resolve_account_alias_builtin_transfer()
 {
    assert_alias_transfer_hints_are_complete(r#"ledger::account::resolve_alias("merchant@")"#);
}

#[test]
fn manifest_access_set_hints_omit_global_wildcard_for_domain_qualified_resolve_account_alias_builtin_transfer()
 {
    assert_alias_transfer_hints_are_complete(
        r#"ledger::account::resolve_alias("merchant@bank.paynet")"#,
    );
}

#[test]
fn manifest_access_set_hints_omit_global_wildcard_for_invalid_domain_qualified_resolve_account_alias_builtin_transfer()
 {
    assert_alias_transfer_hints_are_complete(r#"ledger::account::resolve_alias("merchant@bank.")"#);
}

#[test]
fn manifest_access_set_hints_preserve_coarse_asset_keys_for_dynamic_asset_contract() {
    let src = include_str!("../../test_sources/157_manifest_access_set_hint.ko");
    let compiler = test_mode_compiler();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    assert_no_global_access_key(&hints.read_keys);
    assert_no_global_access_key(&hints.write_keys);
    for key in [super::ASSET_WILDCARD_KEY, super::ASSET_DEF_WILDCARD_KEY] {
        assert!(hints.read_keys.iter().any(|actual| actual == key));
        assert!(hints.write_keys.iter().any(|actual| actual == key));
    }
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let main = find_entrypoint(&entrypoints, "move");
    assert_no_global_access_key(&main.read_keys);
    assert_no_global_access_key(&main.write_keys);
    for key in [super::ASSET_WILDCARD_KEY, super::ASSET_DEF_WILDCARD_KEY] {
        assert!(main.read_keys.iter().any(|actual| actual == key));
        assert!(main.write_keys.iter().any(|actual| actual == key));
    }
    assert_access_hints_complete(main);
}

#[test]
fn manifest_access_set_hints_preserve_global_wildcard_for_opaque_host_calls() {
    let src = include_str!("../../test_sources/158_manifest_access_set_hint.ko");
    let compiler = test_mode_compiler();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("opaque host calls must preserve their conservative wildcard hint");
    assert!(hints.read_keys.iter().any(|key| key == GLOBAL_WILDCARD_KEY));
    assert!(
        hints
            .write_keys
            .iter()
            .any(|key| key == GLOBAL_WILDCARD_KEY)
    );
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let register = find_entrypoint(&entrypoints, "register");
    assert_global_access_fallback(register);
    assert!(!register.access_hints_skipped.is_empty());
}

#[test]
fn internal_lifecycle_access_derivation_decodes_typed_requests() {
    let code_hash = iroha_crypto::Hash::new(b"kotodama lifecycle access hints");
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        7,
        &sample_account_id(),
        0,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let manifest = iroha_data_model::smart_contract::manifest::ContractManifest {
        seiyaku_name: None,
        code_hash: Some(code_hash),
        abi_hash: None,
        compiler_fingerprint: Some("test".to_owned()),
        features_bitmap: Some(0),
        access_set_hints: None,
        entrypoints: None,
        states: None,
        kotoba: None,
        error_codes: None,
        provenance: None,
    };
    let register_code = norito::to_bytes(
        &iroha_data_model::isi::smart_contract_code::RegisterSmartContractCode { manifest },
    )
    .expect("register manifest request");
    let register_bytes = norito::to_bytes(
        &iroha_data_model::isi::smart_contract_code::RegisterSmartContractBytes {
            code_hash,
            code: vec![0, 1, 2, 3],
        },
    )
    .expect("register bytes request");
    let activate = norito::to_bytes(
        &iroha_data_model::isi::smart_contract_code::ActivateContractInstance {
            contract_address: contract_address.clone(),
            code_hash,
        },
    )
    .expect("activate request");
    let remove = norito::to_bytes(
        &iroha_data_model::isi::smart_contract_code::RemoveSmartContractBytes {
            code_hash,
            reason: Some("test cleanup".to_owned()),
        },
    )
    .expect("remove request");
    let mut access = super::AccessSets::default();
    for (request, syscall) in [
        (
            register_code,
            syscalls::SYSCALL_REGISTER_SMART_CONTRACT_CODE,
        ),
        (
            register_bytes,
            syscalls::SYSCALL_REGISTER_SMART_CONTRACT_BYTES,
        ),
        (activate, syscalls::SYSCALL_ACTIVATE_CONTRACT_INSTANCE),
        (remove, syscalls::SYSCALL_REMOVE_SMART_CONTRACT_BYTES),
    ] {
        let literal = format!("0x{}", hex::encode(request));
        assert!(
            super::record_smart_contract_lifecycle_access(&literal, syscall, &mut access).is_some(),
            "typed lifecycle request must decode for syscall {syscall:#x}"
        );
    }

    for key in [
        super::key_contract_code(&code_hash),
        super::key_contract_manifest(&code_hash),
        super::key_contract_instance(&contract_address),
        super::key_contract_instance_code_hash(&code_hash),
    ] {
        assert!(
            access.reads.contains(&key),
            "missing lifecycle read key {key}; got {:?}",
            access.reads
        );
    }
    for key in [
        super::key_contract_code(&code_hash),
        super::key_contract_manifest(&code_hash),
        super::key_contract_instance(&contract_address),
        super::key_contract_instance_code_hash(&code_hash),
    ] {
        assert!(
            access.writes.contains(&key),
            "missing lifecycle write key {key}; got {:?}",
            access.writes
        );
    }
}

#[test]
fn ephemeral_u64_nullifier_helper_is_rejected_from_source() {
    let src = include_str!("../../test_sources/159_ephemeral_u64_nullifier_.ko");
    let compiler = Compiler::new_with_options(CompilerOptions {
        force_zk: true,
        ..CompilerOptions::default()
    });
    let error = compiler
        .compile_source_with_manifest(src)
        .expect_err("invocation-local u64 nullifiers must not be deployable source APIs");
    assert!(
        error.contains("crypto::use_nullifier") && error.contains("K2002"),
        "unexpected nullifier rejection: {error}"
    );
    assert!(
        !error.contains("E_INTERNAL_BUILTIN"),
        "removed nullifier compiler metadata still influenced resolution: {error}"
    );
}

#[test]
fn manifest_access_set_hints_include_static_peer_helpers() {
    let public_key = "ed012059C8A4DA1EBB5380F74ABA51F502714652FDCCE9611FAFB9904E4A3C4D382774";
    let peer = iroha_data_model::peer::PeerId::from(
        public_key
            .parse::<iroha_crypto::PublicKey>()
            .expect("public key"),
    );
    let src = format!(
        r#"
seiyaku Test {{
  kotoage fn peers() authorize("Admin") {{
    ledger::peer::register(Json::parse("{{\"public_key\":\"{public_key}\",\"pop\":[]}}"));
    ledger::peer::unregister(Json::parse("{{\"public_key\":\"{public_key}\"}}"));
  }}
}}
"#
    );
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("static peer helpers should have complete access hints");
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let peers = find_entrypoint(&entrypoints, "peers");
    let peer_key = format!("peer:{peer}");
    assert_access_hints_complete(peers);
    assert_no_global_access_key(&peers.read_keys);
    assert_no_global_access_key(&peers.write_keys);
    assert_eq!(peers.read_keys, std::slice::from_ref(&peer_key));
    assert_eq!(peers.write_keys, [peer_key]);
}

#[test]
fn manifest_access_set_hints_include_subscription_helpers() {
    let src = include_str!("../../test_sources/160_manifest_access_set_hint.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("subscription helpers should have complete access hints");
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let subscription = find_entrypoint(&entrypoints, "subscription");
    let keys = [
        "subscription:trigger_context:bill".to_owned(),
        "subscription:trigger_context:usage".to_owned(),
    ];
    assert_access_hints_complete(subscription);
    assert_no_global_access_key(&subscription.read_keys);
    assert_no_global_access_key(&subscription.write_keys);
    assert_eq!(subscription.read_keys, keys);
    assert_eq!(subscription.write_keys, keys);
}

#[test]
fn manifest_access_set_hints_make_adversarial_static_host_payloads_conservative() {
    let src = include_str!("../../test_sources/161_manifest_access_set_hint.ko");
    let compiler = test_mode_compiler();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("test mode should report incomplete host access hints");
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let entry = find_entrypoint(&entrypoints, "bad_peer");
    assert_eq!(entry.access_hints_complete, Some(false));
    assert_eq!(
        entry.read_keys,
        [
            GLOBAL_WILDCARD_KEY.to_owned(),
            format!("state:{}", ir::TEST_TRIGGER_EVENT_OVERRIDE_KEY),
        ]
    );
    assert_eq!(entry.write_keys, [GLOBAL_WILDCARD_KEY.to_owned()]);
    assert_eq!(
        entry.access_hints_skipped,
        [HINT_SKIP_OPAQUE_ISI.to_owned()]
    );

    let (_bytes, production_manifest) = Compiler::new()
        .compile_source_with_manifest(src)
        .expect("production must preserve conservative incomplete metadata");
    let production_entrypoints = production_manifest.entrypoints.expect("entrypoints");
    let production_entry = find_entrypoint(&production_entrypoints, "bad_peer");
    assert_eq!(production_entry.read_keys, [GLOBAL_WILDCARD_KEY.to_owned()]);
    assert_eq!(production_entry.write_keys, entry.write_keys);
    assert_eq!(
        production_entry.access_hints_complete,
        entry.access_hints_complete
    );
    assert_eq!(
        production_entry.access_hints_skipped,
        entry.access_hints_skipped
    );
}

#[test]
fn manifest_trigger_decl_sets_authority() {
    use iroha_data_model::account::{AccountId, ParsedAccountId};

    let authority_literal = sample_account_literal();
    let src = format!(
        r#"
seiyaku Test {{
  kotoage fn run() authorize("Entry") {{}}
  trigger wake -> run {{
    on time pre_commit;
    authority "{authority_literal}";
  }}
}}
"#
    );
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile manifest");
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let run = find_entrypoint(&entrypoints, "run");
    assert_eq!(run.triggers.len(), 1);
    let trigger = &run.triggers[0];
    assert_eq!(trigger.id.to_string(), "wake");
    assert_eq!(
        trigger.authority,
        Some(
            AccountId::parse_encoded(authority_literal.as_str())
                .map(ParsedAccountId::into_account_id)
                .expect("authority literal"),
        )
    );
}

#[test]
fn manifest_trigger_decl_preserves_namespaced_callback() {
    let src = include_str!("../../test_sources/162_manifest_trigger_decl_pr.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let arm = find_entrypoint(&entrypoints, "arm");
    assert_eq!(arm.triggers.len(), 1);
    let callback = &arm.triggers[0].callback;
    assert_eq!(callback.namespace.as_deref(), Some("callee"));
    assert_eq!(callback.entrypoint, "run");
}

#[test]
fn trigger_callback_dispatches_only_through_cntr_entry_pc() {
    let src = include_str!("../../test_sources/163_trigger_callback_dispatc.ko");
    let compiler = Compiler::new();
    let (bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let run = find_entrypoint(&entrypoints, "run");
    let parsed = ivm_abi::metadata::ProgramMetadata::parse(&bytes).expect("parse metadata");
    let embedded = parsed
        .contract_interface
        .expect("embedded contract interface");
    let run_embedded = embedded
        .entrypoints
        .iter()
        .find(|entry| entry.name == "run")
        .expect("embedded run entrypoint");
    assert_ne!(run_embedded.entry_pc, 0);
    let first_word = u32::from_le_bytes(
        bytes[parsed.code_offset..parsed.code_offset + 4]
            .try_into()
            .expect("raw entry word"),
    );
    assert_eq!(
        instruction::wide::opcode(first_word),
        instruction::wide::control::HALT,
        "raw PC 0 must not dispatch a trigger callback"
    );
    assert_eq!(run.name, "run");
}

#[test]
fn source_order_and_main_name_do_not_select_raw_dispatch() {
    let src = include_str!("../../test_sources/164_source_order_and_main_na.ko");
    let (bytes, manifest) = Compiler::new()
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    assert_eq!(entrypoints.len(), 3);
    let main = find_entrypoint(&entrypoints, "main");
    assert_eq!(main.name, "main");

    let parsed = ivm_abi::metadata::ProgramMetadata::parse(&bytes).expect("parse metadata");
    let embedded = parsed
        .contract_interface
        .expect("embedded contract interface");
    let main_embedded = embedded
        .entrypoints
        .iter()
        .find(|entry| entry.name == "main")
        .expect("embedded main entrypoint");
    let write_embedded = embedded
        .entrypoints
        .iter()
        .find(|entry| entry.name == "write_detail")
        .expect("embedded write_detail entrypoint");
    assert_ne!(main_embedded.entry_pc, 0);
    assert_ne!(write_embedded.entry_pc, 0);
    assert!(
        main_embedded.entry_pc < write_embedded.entry_pc,
        "entrypoint wrappers must be laid out by symbol, not declaration order"
    );
    for entrypoint in [main_embedded, write_embedded] {
        let wrapper_start =
            parsed.code_offset + usize::try_from(entrypoint.entry_pc).expect("entry PC fits usize");
        let wrapper_call = u32::from_le_bytes(
            bytes[wrapper_start..wrapper_start + 4]
                .try_into()
                .expect("wrapper call word"),
        );
        let wrapper_halt = u32::from_le_bytes(
            bytes[wrapper_start + 4..wrapper_start + 8]
                .try_into()
                .expect("wrapper halt word"),
        );
        assert_eq!(
            instruction::wide::opcode(wrapper_call),
            instruction::wide::control::JAL,
            "CNTR entry `{}` must dispatch through its compiler-owned wrapper",
            entrypoint.name
        );
        assert_eq!(
            instruction::wide::opcode(wrapper_halt),
            instruction::wide::control::HALT,
            "CNTR entry `{}` wrapper must terminate after its linked body returns",
            entrypoint.name
        );
    }
    let first_word = u32::from_le_bytes(
        bytes[parsed.code_offset..parsed.code_offset + 4]
            .try_into()
            .expect("raw entry word"),
    );
    assert_eq!(
        instruction::wide::opcode(first_word),
        instruction::wide::control::HALT,
        "raw PC 0 must not imply a `main` entrypoint"
    );
}

include!("../staged_mint_access_hints.rs");

#[test]
fn manifest_trigger_decl_lowers_structured_data_filter() {
    use iroha_data_model::events::{
        EventFilterBox,
        data::{
            DataEventFilter,
            prelude::{AssetEventFilter, AssetEventSet},
        },
    };

    let asset_definition = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("name"),
    );
    let asset_definition_literal = asset_definition.to_string();
    let src = format!(
        r#"
seiyaku Test {{
  kotoage fn run() authorize("Entry") {{}}
  trigger intercept -> run {{
    on data asset added {{
      asset_definition "{asset_definition_literal}";
    }}
  }}
}}
"#
    );
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile manifest");
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let run = find_entrypoint(&entrypoints, "run");
    assert_eq!(run.triggers.len(), 1);
    assert_eq!(
        run.triggers[0].filter,
        EventFilterBox::Data(DataEventFilter::Asset(
            AssetEventFilter::new()
                .for_events(AssetEventSet::Added)
                .for_asset_definition(asset_definition),
        ))
    );
}

#[test]
fn manifest_trigger_decl_lowers_structured_data_filters_for_core_families() {
    use iroha_data_model::{
        DomainId,
        account::{AccountId, ParsedAccountId},
        asset::AssetId,
        events::{
            EventFilterBox,
            data::{
                DataEventFilter,
                prelude::{
                    AccountEventFilter, AccountEventSet, AssetDefinitionEventFilter,
                    AssetDefinitionEventSet, AssetEventFilter, AssetEventSet,
                    ConfigurationEventFilter, ConfigurationEventSet, DomainEventFilter,
                    DomainEventSet, ExecutorEventFilter, ExecutorEventSet, NftEventFilter,
                    NftEventSet, PeerEventFilter, PeerEventSet, RoleEventFilter, RoleEventSet,
                    RwaEventFilter, RwaEventSet, TriggerEventFilter, TriggerEventSet,
                },
            },
        },
        nft::NftId,
        peer::PeerId,
        role::RoleId,
        rwa::RwaId,
        trigger::TriggerId,
    };

    let account_literal = sample_account_literal();
    let account = AccountId::parse_encoded(account_literal.as_str())
        .map(ParsedAccountId::into_account_id)
        .expect("account");
    let peer_literal = "ed0120A98BAFB0663CE08D75EBD506FEC38A84E576A7C9B0897693ED4B04FD9EF2D18D";
    let peer: PeerId = peer_literal.parse().expect("peer");
    let domain: DomainId = DomainId::try_new("wonderland", "universal").expect("domain");
    let asset_definition = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("name"),
    );
    let asset = AssetId::new(asset_definition.clone(), account.clone());
    let asset_literal = asset.canonical_literal();
    let nft: NftId = "n0$wonderland.universal".parse().expect("nft");
    let rwa: RwaId = format!(
        "{}$wonderland.universal",
        iroha_crypto::Hash::prehashed([7; iroha_crypto::Hash::LENGTH])
    )
    .parse()
    .expect("rwa");
    let trigger_id: TriggerId = "wake".parse().expect("trigger");
    let role_id: RoleId = "auditor".parse().expect("role");

    let cases = vec![
        (
            format!(
                r#"
seiyaku Test {{
  kotoage fn run() authorize("Entry") {{}}
  trigger wake -> run {{
    on data peer added {{
      peer "{peer_literal}";
    }}
  }}
}}
"#
            ),
            EventFilterBox::Data(DataEventFilter::Peer(
                PeerEventFilter::new()
                    .for_events(PeerEventSet::Added)
                    .for_peer(peer),
            )),
        ),
        (
            format!(
                r#"
seiyaku Test {{
  kotoage fn run() authorize("Entry") {{}}
  trigger wake -> run {{
    on data domain created {{
      domain "{domain}";
    }}
  }}
}}
"#
            ),
            EventFilterBox::Data(DataEventFilter::Domain(
                DomainEventFilter::new()
                    .for_events(DomainEventSet::Created)
                    .for_domain(domain.clone()),
            )),
        ),
        (
            format!(
                r#"
seiyaku Test {{
  kotoage fn run() authorize("Entry") {{}}
  trigger wake -> run {{
    on data account created {{
      account "{account_literal}";
    }}
  }}
}}
"#
            ),
            EventFilterBox::Data(DataEventFilter::Account(
                AccountEventFilter::new()
                    .for_events(AccountEventSet::Created)
                    .for_account(account.clone()),
            )),
        ),
        (
            format!(
                r#"
seiyaku Test {{
  kotoage fn run() authorize("Entry") {{}}
  trigger wake -> run {{
    on data asset added {{
      asset "{asset_literal}";
      asset_definition "{asset_definition}";
    }}
  }}
}}
"#
            ),
            EventFilterBox::Data(DataEventFilter::Asset(
                AssetEventFilter::new()
                    .for_events(AssetEventSet::Added)
                    .for_asset(asset.clone())
                    .for_asset_definition(asset_definition.clone()),
            )),
        ),
        (
            format!(
                r#"
seiyaku Test {{
  kotoage fn run() authorize("Entry") {{}}
  trigger wake -> run {{
    on data asset_definition created {{
      asset_definition "{asset_definition}";
    }}
  }}
}}
"#
            ),
            EventFilterBox::Data(DataEventFilter::AssetDefinition(
                AssetDefinitionEventFilter::new()
                    .for_events(AssetDefinitionEventSet::Created)
                    .for_asset_definition(asset_definition.clone()),
            )),
        ),
        (
            format!(
                r#"
seiyaku Test {{
  kotoage fn run() authorize("Entry") {{}}
  trigger wake -> run {{
    on data nft created {{
      nft "{nft}";
    }}
  }}
}}
"#
            ),
            EventFilterBox::Data(DataEventFilter::Nft(
                NftEventFilter::new()
                    .for_events(NftEventSet::Created)
                    .for_nft(nft),
            )),
        ),
        (
            format!(
                r#"
seiyaku Test {{
  kotoage fn run() authorize("Entry") {{}}
  trigger wake -> run {{
    on data rwa created {{
      rwa "{rwa}";
    }}
  }}
}}
"#
            ),
            EventFilterBox::Data(DataEventFilter::Rwa(
                RwaEventFilter::new()
                    .for_events(RwaEventSet::Created)
                    .for_rwa(rwa),
            )),
        ),
        (
            format!(
                r#"
seiyaku Test {{
  kotoage fn run() authorize("Entry") {{}}
  trigger wake -> run {{
    on data trigger created {{
      trigger "{trigger_id}";
    }}
  }}
}}
"#
            ),
            EventFilterBox::Data(DataEventFilter::Trigger(
                TriggerEventFilter::new()
                    .for_events(TriggerEventSet::Created)
                    .for_trigger(trigger_id),
            )),
        ),
        (
            format!(
                r#"
seiyaku Test {{
  kotoage fn run() authorize("Entry") {{}}
  trigger wake -> run {{
    on data role created {{
      role "{role_id}";
    }}
  }}
}}
"#
            ),
            EventFilterBox::Data(DataEventFilter::Role(
                RoleEventFilter::new()
                    .for_events(RoleEventSet::Created)
                    .for_role(role_id),
            )),
        ),
        (
            include_str!("../../test_sources/165_manifest_trigger_decl_lo.ko").to_string(),
            EventFilterBox::Data(DataEventFilter::Configuration(
                ConfigurationEventFilter::new().for_events(ConfigurationEventSet::Changed),
            )),
        ),
        (
            include_str!("../../test_sources/166_manifest_trigger_decl_lo.ko").to_string(),
            EventFilterBox::Data(DataEventFilter::Executor(
                ExecutorEventFilter::new().for_events(ExecutorEventSet::Upgraded),
            )),
        ),
    ];

    let compiler = Compiler::new();
    for (src, expected_filter) in cases {
        let (_bytes, manifest) = compiler
            .compile_source_with_manifest(&src)
            .expect("compile manifest");
        let entrypoints = manifest.entrypoints.expect("entrypoints present");
        let run = find_entrypoint(&entrypoints, "run");
        assert_eq!(run.triggers.len(), 1);
        assert_eq!(run.triggers[0].filter, expected_filter);
    }
}

#[test]
fn manifest_trigger_decl_lowers_pipeline_filter() {
    use iroha_data_model::events::{
        EventFilterBox,
        pipeline::{BlockEventFilter, BlockStatus, PipelineEventFilterBox},
    };

    let src = include_str!("../../test_sources/167_manifest_trigger_decl_lo.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let run = find_entrypoint(&entrypoints, "run");
    assert_eq!(run.triggers.len(), 1);
    assert_eq!(
        run.triggers[0].filter,
        EventFilterBox::Pipeline(PipelineEventFilterBox::Block(
            BlockEventFilter::new().for_status(BlockStatus::Approved),
        ))
    );
}

#[test]
fn access_hint_diagnostics_report_isi_wildcards() {
    let src = include_str!("../../test_sources/168_access_hint_diagnostics_.ko");
    let compiler = test_mode_compiler();
    let (_bytes, _manifest, diag) = compiler
        .compile_source_with_manifest_and_diagnostics(src)
        .expect("compile manifest");
    assert!(diag.isi_wildcards > 0);
    assert_eq!(diag.state_wildcards, 0);
}

#[test]
fn access_hint_diagnostics_report_literal_trigger_spec_decode_failures() {
    let src = include_str!("../../test_sources/169_access_hint_diagnostics_.ko");
    let compiler = test_mode_compiler();
    let (_bytes, manifest, diag) = compiler
        .compile_source_with_manifest_and_diagnostics(src)
        .expect("compile manifest");
    assert_eq!(diag.literal_trigger_spec_decode_failures, 1);
    assert_eq!(diag.isi_wildcards, 1);
    assert_eq!(diag.state_wildcards, 0);
    assert!(!diag.is_empty());

    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let register = find_entrypoint(&entrypoints, "register");
    assert_eq!(register.access_hints_complete, Some(false));
    assert_eq!(
        register.access_hints_skipped,
        vec![HINT_SKIP_LITERAL_TRIGGER_SPEC_DECODE.to_string()]
    );
}

#[test]
fn production_accepts_dynamic_state_path_access_fallback() {
    let src = include_str!("../../test_sources/170_production_accepts_dynam.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("dynamic state fallback should be deployable in production");
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let read = find_entrypoint(&entrypoints, "read");
    assert_no_global_access_key(&read.read_keys);
    assert_no_global_access_key(&read.write_keys);
    assert!(read.read_keys.iter().any(|key| key == STATE_WILDCARD_KEY));
    assert!(read.write_keys.is_empty());
    assert_eq!(read.access_hints_complete, Some(false));
    assert_eq!(
        read.access_hints_skipped,
        vec![HINT_SKIP_DYNAMIC_STATE_PATH.to_string()]
    );
}

#[test]
fn production_rejects_literal_trigger_spec_decode_failures_with_hint() {
    let src = include_str!("../../test_sources/171_production_rejects_liter.ko");
    let compiler = Compiler::new();
    let err = compiler
        .compile_source_with_manifest(src)
        .expect_err("production should reject undecodable literal trigger specs");
    assert!(err.contains("E_ACCESS_INCOMPLETE"));
    assert!(err.contains(HINT_SKIP_LITERAL_TRIGGER_SPEC_DECODE));
}

#[test]
fn production_rejects_raw_call_contract_surface() {
    let src = include_str!("../../test_sources/172_production_rejects_raw_c.ko");
    let error = Compiler::new()
        .compile_source_with_manifest(src)
        .expect_err("raw contract-call bridge must not reach production admission");
    assert!(
        error.contains("K1001") || error.contains("unknown function or builtin"),
        "{error}"
    );
}

#[test]
fn production_contract_invoke_quantity2_is_typed_and_conservative() {
    let src = include_str!("../../test_sources/173_production_contract_invo.ko");
    let (bytes, manifest) = Compiler::new()
        .compile_source_with_manifest(src)
        .expect("compile exact typed nested call");
    let parsed = ProgramMetadata::parse(&bytes).expect("parse metadata");
    assert!(
        bytes[parsed.code_offset..].chunks_exact(4).any(|chunk| {
            let word = u32::from_le_bytes(<[u8; 4]>::try_from(chunk).expect("instruction word"));
            instruction::wide::opcode(word) == instruction::wide::system::SYSTEM
                && encoding::wide::decode_syscallx(word)
                    == ivm_abi::syscalls::SYSCALL_CALL_CONTRACT_QUANTITY2
        }),
        "typed nested call must emit only its production schema-bound syscall"
    );
    let entrypoints = manifest.entrypoints.expect("entrypoints");
    let entry = find_entrypoint(&entrypoints, "relay");
    assert_eq!(entry.read_keys, [GLOBAL_WILDCARD_KEY.to_owned()]);
    assert_eq!(entry.write_keys, [GLOBAL_WILDCARD_KEY.to_owned()]);
    assert_eq!(entry.access_hints_complete, Some(false));
    assert_eq!(
        entry.access_hints_skipped,
        [HINT_SKIP_CONTRACT_CALL_TARGET.to_owned()]
    );
}

#[test]
fn production_contract_invoke_quantity2_rejects_dynamic_schema_selectors() {
    for (source_fragment, expected) in [
        (
            "entrypoint: selector, returns: \"quantity\"",
            "E_CONTRACT_ENTRYPOINT_LITERAL",
        ),
        (
            "entrypoint: \"swap_exact_in_quote_public\", returns: selector",
            "E_CONTRACT_RETURN_SCHEMA",
        ),
        (
            "entrypoint: \"swap_exact_in_quote_public\", returns: \"int\"",
            "E_CONTRACT_RETURN_SCHEMA",
        ),
    ] {
        let source = format!(
            r#"
seiyaku Test {{
  kotoage fn relay(bytes target, string selector, quantity amount, quantity minimum) -> quantity authorize("Entry") {{
    return contract::invoke(
      contract: target,
      {source_fragment},
      amount_in: amount,
      min_out: minimum
    );
  }}
}}
"#
        );
        let error = Compiler::new()
            .compile_source_with_manifest(&source)
            .expect_err("dynamic or unsupported nested-call schema must fail closed");
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn production_accepts_opaque_isi_access_fallback() {
    let src = include_str!("../../test_sources/174_production_accepts_opaqu.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("opaque ISI fallback should be deployable in production");
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let register = find_entrypoint(&entrypoints, "register");
    assert_global_access_fallback(register);
    assert_eq!(
        register.access_hints_skipped,
        vec![HINT_SKIP_OPAQUE_ISI.to_string()]
    );
}

#[test]
fn production_preserves_dynamic_asset_definition_transfer_coarse_hints() {
    let src = include_str!("../../test_sources/175_production_preserves_dyn.ko");

    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("dynamic asset transfers should use coarse asset access hints");
    let hints = manifest
        .access_set_hints
        .expect("production must preserve coarse wildcard access hints");
    for key in [super::ASSET_WILDCARD_KEY, super::ASSET_DEF_WILDCARD_KEY] {
        assert!(hints.read_keys.iter().any(|actual| actual == key));
        assert!(hints.write_keys.iter().any(|actual| actual == key));
    }
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let move_entry = find_entrypoint(&entrypoints, "move");
    assert_no_global_access_key(&move_entry.read_keys);
    assert_no_global_access_key(&move_entry.write_keys);
    for key in [super::ASSET_WILDCARD_KEY, super::ASSET_DEF_WILDCARD_KEY] {
        assert!(move_entry.read_keys.iter().any(|actual| actual == key));
        assert!(move_entry.write_keys.iter().any(|actual| actual == key));
    }
    assert_access_hints_complete(move_entry);
}

#[test]
fn production_accepts_fixed_asset_dynamic_account_transfer_hints() {
    let asset_literal = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
    let src = format!(
        r#"
seiyaku Test {{
  kotoage fn move(AccountId from, AccountId to, quantity amount) authorize("Admin") {{
    ledger::asset::transfer(
      source: from,
      destination: to,
      asset_definition: AssetDefinitionId::parse("{asset_literal}"),
      amount: amount,
      dataspace: DataSpaceId::parse("0"),
    );
  }}
}}
"#
    );

    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("fixed asset dynamic accounts should have bounded access hints");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    assert!(
        !hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()),
        "fixed asset transfers should not require global read wildcards"
    );
    assert!(
        !hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()),
        "fixed asset transfers should not require global write wildcards"
    );
    assert_no_global_access_key(&hints.read_keys);
    assert_no_global_access_key(&hints.write_keys);
    assert!(
        hints
            .read_keys
            .contains(&format!("asset_def:{asset_literal}"))
    );
    assert!(
        hints
            .write_keys
            .contains(&format!("asset_def:{asset_literal}"))
    );
    let entrypoints = manifest.entrypoints.expect("entrypoints present");
    let move_entry = find_entrypoint(&entrypoints, "move");
    assert_access_hints_complete(move_entry);
}

#[test]
fn production_propagates_asset_definition_helper_return_into_access_hints() {
    let asset_literal = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
    let src = format!(
        r#"
seiyaku Test {{
  fn settlement_asset() -> AssetDefinitionId {{
    let asset = AssetDefinitionId::parse("{asset_literal}");
    return asset;
  }}

  kotoage fn move(AccountId from, AccountId to, quantity amount) authorize("Admin") {{
    let asset = settlement_asset();
    ledger::asset::transfer(
      source: from,
      destination: to,
      asset_definition: asset,
      amount: amount,
      dataspace: DataSpaceId::parse("0"),
    );
  }}
}}
"#
    );

    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("literal asset helper return should feed access hints");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    assert!(!hints.read_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert!(!hints.write_keys.contains(&GLOBAL_WILDCARD_KEY.to_string()));
    assert_no_global_access_key(&hints.read_keys);
    assert_no_global_access_key(&hints.write_keys);
    assert!(
        hints
            .read_keys
            .contains(&format!("asset_def:{asset_literal}"))
    );
    assert!(
        hints
            .write_keys
            .contains(&format!("asset_def:{asset_literal}"))
    );
}

#[test]
fn explicit_global_wildcards_are_rejected() {
    let src = include_str!("../../test_sources/176_explicit_global_wildcard.ko");
    let compiler = Compiler::new();
    let err = compiler
        .compile_source_with_manifest(src)
        .expect_err("manual access hints should be rejected");
    assert!(err.contains("access metadata is generated by the compiler"));
}

#[test]
fn manifest_access_set_hints_rejects_explicit_access() {
    let account_literal = sample_account_literal();
    let account_key = format!("account:{account_literal}");
    let src = format!(
        r#"
seiyaku Test {{
  #[access(read="{account_key}", write="{account_key}")]
  kotoage fn move(AccountId from, AccountId to, AssetDefinitionId asset, quantity amount) authorize("Admin") {{
    ledger::asset::transfer(
      source: from,
      destination: to,
      asset_definition: asset,
      amount: amount,
      dataspace: DataSpaceId::parse("0"),
    );
  }}
}}
"#
    );
    let compiler = Compiler::new();
    let err = compiler
        .compile_source_with_manifest(&src)
        .expect_err("manual access hints should be rejected");
    assert!(err.contains("access metadata is generated by the compiler"));
}

#[test]
fn manifest_access_set_hints_include_literal_map_keys() {
    let src = include_str!("../../test_sources/177_manifest_access_set_hint.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    let literal_key = canonical_numeric_state_key("Foo", ir::DataRefKind::Int, "1");
    assert_eq!(hints.read_keys, vec![literal_key.clone()]);
    assert_eq!(hints.write_keys, vec![literal_key]);
}

#[test]
fn manifest_access_set_hints_use_norito_i64_for_bool_map_keys() {
    let src = include_str!("../../test_sources/178_manifest_access_set_hint.ko");
    let (_bytes, manifest) = Compiler::new()
        .compile_source_with_manifest(src)
        .expect("compile bool map access hints");
    let hints = manifest.access_set_hints.expect("access hints");
    let encoded = norito::to_bytes(&1_i64).expect("encode canonical bool map key");
    let literal_key = format!("state:Foo/{}", hex::encode(encoded));
    assert!(hints.read_keys.contains(&literal_key), "{hints:?}");
    assert!(hints.write_keys.contains(&literal_key), "{hints:?}");
}

#[test]
fn manifest_access_set_hints_support_canonical_quantity_map_keys() {
    let src = include_str!("../../test_sources/179_manifest_access_set_hint.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("quantity is a canonical-Norito durable map key");
    let hints = manifest.access_set_hints.expect("access hints");
    let literal_key = canonical_numeric_state_key("Foo", ir::DataRefKind::Quantity, "7");
    assert!(hints.read_keys.contains(&literal_key), "{hints:?}");
    assert!(hints.write_keys.contains(&literal_key), "{hints:?}");
    assert_eq!(
        hints
            .read_keys
            .iter()
            .filter(|key| key.starts_with("state:Foo/"))
            .count(),
        1,
        "7.00 and 7 must canonicalize to the same quantity key"
    );
}

#[test]
fn manifest_access_set_hints_include_literal_pointer_map_keys() {
    let src = include_str!("../../test_sources/180_manifest_access_set_hint.ko");
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    let tlv = super::encode_pointer_tlv_bytes(super::ir::DataRefKind::Name, "alice")
        .expect("encode pointer tlv");
    let raw = format!("0x{}", hex::encode(tlv));
    let path = super::state_path_for_norito_key("Foo", &raw).expect("path");
    let expected = format!("state:{path}");
    assert!(hints.read_keys.contains(&expected));
    assert!(hints.write_keys.contains(&expected));
}

#[test]
fn manifest_access_set_hints_include_create_trigger() {
    use std::str::FromStr;

    use iroha_data_model::{
        account::AccountId,
        events::{EventFilterBox, execute_trigger::ExecuteTriggerEventFilter},
        name::Name,
        transaction::{Executable, IvmBytecode},
        trigger::{
            Trigger, TriggerId,
            action::{Action, Repeats},
        },
    };

    let trigger_id = TriggerId::new(Name::from_str("wake").expect("trigger name"));
    let authority = AccountId::new(
        "ed0120A98BAFB0663CE08D75EBD506FEC38A84E576A7C9B0897693ED4B04FD9EF2D18D"
            .parse()
            .expect("public key"),
    );
    let filter = EventFilterBox::ExecuteTrigger(ExecuteTriggerEventFilter::new());
    let action = Action::new(
        Executable::Ivm(IvmBytecode::from_compiled(Vec::new())),
        Repeats::Indefinitely,
        authority,
        filter,
    );
    let trigger = Trigger::new(trigger_id.clone(), action);
    let json_value = norito::json::to_value(&trigger).expect("trigger json value");
    let raw_json = norito::json::to_string(&json_value).expect("trigger json");
    let escaped = raw_json.replace('\\', "\\\\").replace('"', "\\\"");
    let src = format!(
        r#"seiyaku Test {{ kotoage fn main() authorize("Admin") {{ ledger::trigger::create(Json::parse("{escaped}")); }} }}"#
    );
    let compiler = Compiler::new();
    let (_bytes, manifest) = compiler
        .compile_source_with_manifest(&src)
        .expect("compile manifest");
    let hints = manifest
        .access_set_hints
        .expect("expected access_set_hints");
    let trigger_key = format!("trigger:{trigger_id}");
    let repetitions_key = format!("trigger.repetitions:{trigger_id}");
    assert!(hints.read_keys.contains(&trigger_key));
    assert!(hints.write_keys.contains(&trigger_key));
    assert!(hints.write_keys.contains(&repetitions_key));
}

#[test]
fn state_path_for_norito_key_uses_reversible_canonical_hex() {
    let base = "Map";
    let raw = "0x6162";
    assert_eq!(
        super::state_path_for_norito_key(base, raw).as_deref(),
        Some("Map/6162")
    );
}

#[test]
fn state_codegen_rejects_legacy_name_literal_carrier() {
    let path = ir::Temp(0);
    let strings = HashMap::from([((0, path), "legacy".to_owned())]);
    let kinds = HashMap::from([((0, path), ir::DataRefKind::Name)]);
    let error = super::state_path_literal_data_key(0, path, &strings, &kinds)
        .expect_err("Name must not remain a state-path carrier");
    assert!(error.contains("expected NoritoBytes(StatePath)"), "{error}");
}

#[test]
fn entry_spills_use_stack_frame() {
    // The compiler pipeline may use a few MiB of stack in debug builds; run this test on a
    // larger stack so it doesn't depend on the test harness' thread stack size.
    std::thread::Builder::new()
        .name("kotodama_entry_spills_use_stack_frame".to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let mut src = String::from("seiyaku SpillTest {\n  fn main() -> int {\n");
            let count = 32;
            for i in 0..count {
                let value = i + 1;
                src.push_str(&format!("    let a{i} = {value};\n"));
            }
            src.push_str("    let sum = ");
            for i in 0..count {
                if i > 0 {
                    src.push_str(" + ");
                }
                src.push_str(&format!("a{i}"));
            }
            src.push_str(";\n    return sum;\n  }\n}\n");

            let parsed = crate::parser::parse(&src).expect("parse spill test");
            let typed = crate::semantic::analyze(&parsed).expect("type spill test");
            let ir_prog = crate::ir::lower(&typed).expect("lower spill test");
            let func = ir_prog
                .functions
                .iter()
                .find(|func| func.name == "main")
                .expect("main function");
            let alloc = crate::regalloc::allocate(func);
            assert!(
                !alloc.stack.is_empty(),
                "expected spills to allocate stack slots"
            );
            assert!(alloc.frame_size > 0, "expected non-zero frame size");
        })
        .expect("spawn large-stack test thread")
        .join()
        .expect("test thread panicked");
}
