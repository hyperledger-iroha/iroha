//! Tests for Kotodama parsing, semantics, and compilation.

use crate::common;
use iroha_crypto as _;
use iroha_data_model::{
    nexus::{DataSpaceId, LaneId},
    prelude::Quantity,
};
use ivm::{
    ProgramMetadata, axt, encoding, instruction,
    kotodama::{
        ast as kd_ast,
        ast::BinaryOp,
        compiler::{Compiler, CompilerMode, CompilerOptions},
        parser::parse as parse_source,
        semantic::analyze,
    },
    syscalls,
};

fn parse_meta_offset(code: &[u8]) -> Result<(ProgramMetadata, usize), ivm::VMError> {
    ProgramMetadata::parse(code).map(|parsed| (parsed.metadata, parsed.code_offset))
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn test_compiler() -> Compiler {
    Compiler::new_with_options(CompilerOptions {
        mode: CompilerMode::Test,
        ..CompilerOptions::default()
    })
}

fn select_test_entrypoint(
    vm: &mut ivm::IVM,
    program: &[u8],
    report: &ivm::kotodama::compiler::CompileReport,
    name: &str,
) {
    let parsed = ProgramMetadata::parse(program).expect("parse Kotodama test artifact");
    assert!(
        parsed.contract_interface.is_none(),
        "test-mode artifacts must not embed a deployable CNTR section"
    );
    let implementation = format!("__entrypoint_impl__{name}");
    let function = report
        .budget_report
        .iter()
        .find(|function| function.function_name == implementation)
        .or_else(|| {
            report
                .budget_report
                .iter()
                .find(|function| function.function_name == name)
        })
        .unwrap_or_else(|| panic!("missing test entrypoint `{name}`"));
    let return_offset = program
        .len()
        .checked_sub(parsed.header_len + core::mem::size_of::<u32>())
        .expect("test artifact contains compiler-owned terminal HALT");
    assert_eq!(
        program[program.len() - core::mem::size_of::<u32>()..],
        encoding::wide::encode_halt().to_le_bytes(),
        "test artifact must end with the compiler-owned terminal HALT"
    );
    vm.set_register(
        1,
        u64::try_from(return_offset).expect("test return PC fits u64"),
    );
    let pc =
        u64::try_from(parsed.prefix_len()).expect("program prefix fits u64") + function.pc_start;
    vm.set_program_counter(pc)
        .unwrap_or_else(|error| panic!("select test entrypoint `{name}`: {error:?}"));
}

fn parse(source: &str) -> Result<kd_ast::Program, String> {
    parse_source(source)
}

fn assert_compile_cases(cases: &[(&str, &str, bool)]) {
    for &(name, source, test_mode) in cases {
        let compiler = if test_mode {
            test_compiler()
        } else {
            Compiler::new()
        };
        let code = compiler
            .compile_source(source)
            .unwrap_or_else(|error| panic!("{name} should compile: {error}"));
        assert!(!code.is_empty(), "{name} produced an empty artifact");
    }
}

fn assert_compile_rejection_cases(cases: &[(&str, &str, &str)]) {
    for &(name, source, expected) in cases {
        let error = match Compiler::new().compile_source(source) {
            Ok(_) => panic!("{name} should be rejected"),
            Err(error) => error,
        };
        assert!(
            error.contains(expected),
            "{name}: expected `{expected}`, got {error}"
        );
    }
}

fn assert_semantic_rejection_cases(cases: &[(&str, &str, &str)]) {
    for &(name, source, expected) in cases {
        let program = parse(source).unwrap_or_else(|error| panic!("{name} should parse: {error}"));
        let error = match analyze(&program) {
            Ok(_) => panic!("{name} should be rejected"),
            Err(error) => error,
        };
        assert!(
            error.message().contains(expected),
            "{name}: expected `{expected}`, got {}",
            error.message(),
        );
    }
}

#[test]
fn representative_sources_compile_in_their_required_modes() {
    assert_compile_cases(&[
        (
            "string equality",
            "seiyaku StringEquality { view fn f() { let _x = \"hi\" == \"hi\"; } }",
            false,
        ),
        (
            "IrohaSwap sample",
            include_str!("../../kotodama_lang/src/samples/irohaswap.ko"),
            true,
        ),
        (
            "prediction-market demo",
            include_str!("../../../demo/prediction_market.ko"),
            true,
        ),
        (
            "quantity arithmetic",
            include_str!(
                "fixtures/kotodama_integration/quantity_arithmetic_compiles_without_implicit_conversion_01.ko"
            ),
            false,
        ),
        (
            "fractional quantity",
            include_str!(
                "fixtures/kotodama_integration/fractional_quantity_literal_is_accepted_contextually_01.ko"
            ),
            false,
        ),
        (
            "pointer constructors",
            include_str!("fixtures/kotodama_integration/pointer_constructors_compile_01.ko"),
            true,
        ),
        (
            "authorized public function",
            include_str!(
                "fixtures/kotodama_integration/public_function_with_permission_is_allowed_01.ko"
            ),
            false,
        ),
        (
            "unary operators",
            "seiyaku UnaryOps { view fn f(int a, bool b) { let c = -a; let d = !b; } }",
            false,
        ),
    ]);
}

#[test]
fn tuple_destructure_and_field_access() {
    // Destructure a tuple literal into (a,b) and sum; also exercise direct field access `(1,2).1`
    let src = "seiyaku TupleDestructure { view fn sum() -> int { let (a,b) = (3,4); let c = (1,2).1; return a + b + c; } }";
    let code = Compiler::new()
        .compile_source(src)
        .expect("compile tuple destructure");
    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&code).unwrap();
    common::select_kotodama_entrypoint(&mut vm, &code, "sum");
    match vm.run() {
        Ok(_) => {
            eprintln!("tuple_destructure_and_field_access r10={}", vm.register(10));
            assert_eq!(common::decode_i64_register(&vm, 10), 3 + 4 + 2);
        }
        Err(e) => {
            panic!("vm run error: {e:?}");
        }
    }
}

#[test]
fn tuple_var_member_access() {
    // Bind a tuple to a name and use member access on it.
    let src = "seiyaku TupleMember { view fn f() -> int { let t = (5,6); return t.0 + t.1; } }";
    let code = Compiler::new()
        .compile_source(src)
        .expect("compile tuple var member");
    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&code).unwrap();
    common::select_kotodama_entrypoint(&mut vm, &code, "f");
    match vm.run() {
        Ok(_) => {
            eprintln!("tuple_var_member_access r10={}", vm.register(10));
            assert_eq!(common::decode_i64_register(&vm, 10), 11);
        }
        Err(e) => panic!("vm run error: {e:?}"),
    }
}

#[test]
fn call_function_with_tuple_return() {
    let src = include_str!("fixtures/kotodama_integration/call_function_with_tuple_return_01.ko");
    let code = Compiler::new()
        .compile_source(src)
        .expect("compile tuple-returning call");
    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&code).expect("load program");
    common::select_kotodama_entrypoint(&mut vm, &code, "main");
    vm.run().expect("run tuple call");
    assert_eq!(common::decode_i64_register(&vm, 10), 56);
}

#[test]
fn representative_invalid_sources_fail_with_stable_diagnostics() {
    assert_compile_rejection_cases(&[
        (
            "negative quantity conversion",
            include_str!(
                "fixtures/kotodama_integration/negative_quantity_conversion_is_rejected_01.ko"
            ),
            "E_NEGATIVE_QUANTITY",
        ),
        (
            "implicit quantity-to-int conversion",
            include_str!(
                "fixtures/kotodama_integration/implicit_quantity_to_int_conversion_is_rejected_01.ko"
            ),
            "expected int, got quantity",
        ),
        (
            "peer registration without permission",
            include_str!("fixtures/kotodama_integration/register_peer_requires_permission_01.ko"),
            "authorize",
        ),
        (
            "indirect sensitive call",
            include_str!(
                "fixtures/kotodama_integration/indirect_sensitive_calls_require_permission_01.ko"
            ),
            "authorize",
        ),
        (
            "while loop",
            include_str!("fixtures/kotodama_integration/while_loops_are_rejected_in_v1_01.ko"),
            "while",
        ),
        (
            "removed Map indexing",
            "module RemovedMap { fn f(Map<int, int> m, int k) -> int { return m[k]; } }",
            "Map",
        ),
        (
            "removed Map constructor",
            "module RemovedMap { fn make() -> int { return Map::new(); } }",
            "Map",
        ),
        (
            "unbounded StateMap iteration",
            include_str!(
                "fixtures/kotodama_integration/unbounded_state_map_iteration_is_rejected_01.ko"
            ),
            "StateMap iteration requires `.take(N)` or `.range(start, end)`",
        ),
        (
            "uninferable StateMap iteration bound",
            include_str!(
                "fixtures/kotodama_integration/unbounded_state_map_iteration_cannot_infer_a_limit_01.ko"
            ),
            "StateMap iteration requires `.take(N)` or `.range(start, end)`",
        ),
    ]);
}

#[test]
fn assert_builtin_obeys_truthiness() {
    let compiler = test_compiler();

    let (pass, _manifest, pass_report) = compiler
        .compile_source_with_manifest_and_report(
            "seiyaku AssertTrue { view fn main() { test::assert(true); } }",
        )
        .expect("compile passing assert");
    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&pass).expect("load passing assert");
    select_test_entrypoint(&mut vm, &pass, &pass_report, "main");
    vm.run().expect("test::assert(true) should not abort");

    let (fail, _manifest, fail_report) = compiler
        .compile_source_with_manifest_and_report(
            "seiyaku AssertFalse { view fn main() { test::assert(false); } }",
        )
        .expect("compile failing assert");
    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&fail).expect("load failing assert");
    select_test_entrypoint(&mut vm, &fail, &fail_report, "main");
    let err = vm.run().expect_err("test::assert(false) should abort");
    assert!(matches!(err, ivm::VMError::AssertionFailed));
}

#[test]
fn many_string_literals_load_under_wide_guard() {
    // Exercise pointer literal emission with offsets beyond the wide 8-bit range.
    let mut src = String::from("seiyaku Literals { kotoage fn main() authorize(\"Test\") {");
    for i in 0..32 {
        src.push_str(&format!(" debug::info(\"literal_{i}\");"));
    }
    src.push_str(" return;");
    src.push_str("} }");

    let code = Compiler::new()
        .compile_source(&src)
        .expect("compile program with many literals");
    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&code)
        .expect("wide guard must accept Kotodama output");
}

#[test]
fn compile_emits_core_query_get_helpers() {
    let src =
        include_str!("fixtures/kotodama_integration/compile_emits_core_query_get_helpers_01.ko");
    let code = test_compiler().compile_source(src).expect("compile");
    let (_, off) = parse_meta_offset(&code).unwrap();
    let code_region = &code[off..];
    for (name, syscall) in [
        ("CORE_QUERY_GET(account)", syscalls::SYSCALL_CORE_QUERY_GET),
        (
            "CORE_QUERY_GET(asset_definition)",
            syscalls::SYSCALL_CORE_QUERY_GET,
        ),
        ("CORE_QUERY_GET(domain)", syscalls::SYSCALL_CORE_QUERY_GET),
        ("CORE_QUERY_GET(nft)", syscalls::SYSCALL_CORE_QUERY_GET),
        ("QUERY_GET_PARAMETER", syscalls::SYSCALL_QUERY_GET_PARAMETER),
        (
            "QUERY_GET_CONTRACT_MANIFEST",
            syscalls::SYSCALL_QUERY_GET_CONTRACT_MANIFEST,
        ),
        (
            "QUERY_GET_CONTRACT_INSTANCE",
            syscalls::SYSCALL_QUERY_GET_CONTRACT_INSTANCE,
        ),
    ] {
        let want = encoding::wide::encode_syscallx(syscall).to_le_bytes();
        assert!(
            code_region.windows(want.len()).any(|window| window == want),
            "{name} syscall not found"
        );
    }
}

#[test]
fn compile_emits_zk_vrf_read_helpers() {
    let src = include_str!("fixtures/kotodama_integration/compile_emits_zk_vrf_read_helpers_01.ko");
    let code = test_compiler().compile_source(src).expect("compile");
    let (_, off) = parse_meta_offset(&code).unwrap();
    let code_region = &code[off..];
    for (name, syscall) in [
        ("ZK_ROOTS_GET", syscalls::SYSCALL_ZK_ROOTS_GET),
        ("ZK_VOTE_GET_TALLY", syscalls::SYSCALL_ZK_VOTE_GET_TALLY),
        ("VRF_EPOCH_SEED", syscalls::SYSCALL_VRF_EPOCH_SEED),
    ] {
        let want = encoding::wide::encode_sys(instruction::wide::system::SCALL, syscall as u8)
            .to_le_bytes();
        assert!(
            code_region.windows(want.len()).any(|window| window == want),
            "{name} syscall not found"
        );
    }
}

#[test]
fn compile_emits_state_introspection_helpers() {
    let src = include_str!(
        "fixtures/kotodama_integration/compile_emits_state_introspection_helpers_01.ko"
    );
    let code = Compiler::new().compile_source(src).expect("compile");
    let (_, off) = parse_meta_offset(&code).unwrap();
    let code_region = &code[off..];
    for (name, syscall) in [
        ("STATE_KEYS", syscalls::SYSCALL_STATE_KEYS),
        ("STATE_HAS", syscalls::SYSCALL_STATE_HAS),
        ("STATE_LEN", syscalls::SYSCALL_STATE_LEN),
        ("STATE_COUNT", syscalls::SYSCALL_STATE_COUNT),
    ] {
        let want = encoding::wide::encode_syscallx(syscall).to_le_bytes();
        assert!(
            code_region.windows(want.len()).any(|window| window == want),
            "{name} syscall not found"
        );
    }
}

#[test]
fn for_each_map_mutation_is_rejected() {
    // Mutation of the iterated map inside the loop must be rejected.
    let src = include_str!("fixtures/kotodama_integration/for_each_map_mutation_is_rejected_01.ko");
    let prog = parse(src).expect("parse");
    let err = analyze(&prog).expect_err("should reject mutation during iteration");
    assert_eq!(err.code(), "E_ITER_MUTATION");
}

#[test]
fn compile_and_run_add() {
    let src = "seiyaku Add { fn add(int a, int b) -> int { return a + b; } view fn main() -> int { return add(a: 4, b: 7); } }";
    let compiler = Compiler::new();
    let code = compiler.compile_source(src).expect("compile failed");
    let (meta, off) = parse_meta_offset(&code).unwrap();
    assert_eq!(meta.mode, 0);
    assert_eq!(meta.version_minor, 1);
    assert!(
        off > 17,
        "self-describing artifacts must prefix code with CNTR"
    );

    let mut vm = ivm::IVM::new(u64::MAX);
    // Decode trace left disabled by default; first-words dump is printed above.
    vm.load_program(&code).unwrap();
    common::select_kotodama_entrypoint(&mut vm, &code, "main");
    vm.run().expect("execution failed");
    assert_eq!(common::decode_i64_register(&vm, 10), 11);
}

#[test]
fn state_allocations_do_not_clobber_params() {
    let src =
        include_str!("fixtures/kotodama_integration/state_allocations_do_not_clobber_params_01.ko");
    let code = Compiler::new().compile_source(src).expect("compile failed");
    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&code).unwrap();
    common::select_kotodama_entrypoint(&mut vm, &code, "main");
    vm.run().expect("execution failed");
    assert_eq!(common::decode_i64_register(&vm, 10), 42);
}

#[test]
fn triple_nested_struct_field_access() {
    // Deeply nested struct fields: d.c.b.a.x
    let src = include_str!("fixtures/kotodama_integration/triple_nested_struct_field_access_01.ko");
    let code = ivm::KotodamaCompiler::new()
        .compile_source(src)
        .expect("compile triple nested access");
    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&code).unwrap();
    common::select_kotodama_entrypoint(&mut vm, &code, "f");
    vm.run().expect("execute");
    assert_eq!(common::decode_i64_register(&vm, 10), 5);
}

#[test]
fn triple_nested_struct_field_mixed_named_numeric_access() {
    // Mixed access: d.c.0.a.x where D { (B, int) c }
    let src = include_str!(
        "fixtures/kotodama_integration/triple_nested_struct_field_mixed_named_numeric_access_01.ko"
    );
    let code = ivm::KotodamaCompiler::new()
        .compile_source(src)
        .expect("compile mixed named/numeric access");
    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&code).unwrap();
    common::select_kotodama_entrypoint(&mut vm, &code, "f");
    vm.run().expect("execute");
    assert_eq!(common::decode_i64_register(&vm, 10), 7);
}

#[test]
fn invalid_field_index_and_range_cases_report_stable_semantic_errors() {
    assert_semantic_rejection_cases(&[
        (
            "numeric struct field",
            include_str!(
                "fixtures/kotodama_integration/invalid_numeric_on_struct_reports_error_01.ko"
            ),
            "unknown field '0' on struct A",
        ),
        (
            "named tuple field",
            include_str!(
                "fixtures/kotodama_integration/invalid_named_on_tuple_reports_error_01.ko"
            ),
            "unknown field 'a' on tuple",
        ),
        (
            "tuple index bounds",
            include_str!(
                "fixtures/kotodama_integration/invalid_numeric_tuple_index_reports_error_01.ko"
            ),
            "tuple index 3 out of bounds",
        ),
        (
            "struct tuple index",
            include_str!(
                "fixtures/kotodama_integration/tuple_index_on_non_tuple_reports_type_01.ko"
            ),
            "tuple index on non-tuple type struct A",
        ),
        (
            "integer tuple index",
            include_str!(
                "fixtures/kotodama_integration/tuple_index_on_non_tuple_int_reports_type_01.ko"
            ),
            "tuple index on non-tuple type int",
        ),
        (
            "unknown struct field",
            include_str!(
                "fixtures/kotodama_integration/unknown_field_on_struct_reports_available_fields_01.ko"
            ),
            "unknown field 'z' on struct A (available: x, y)",
        ),
        (
            "named integer field",
            include_str!(
                "fixtures/kotodama_integration/invalid_named_on_non_struct_reports_error_01.ko"
            ),
            "unknown field 'foo' on type int",
        ),
        (
            "indexing non-map",
            include_str!(
                "fixtures/kotodama_integration/invalid_indexing_on_non_map_reports_error_01.ko"
            ),
            "indexing not supported on this type",
        ),
        (
            "inverted range",
            include_str!("fixtures/kotodama_integration/range_end_less_than_start_rejected_01.ko"),
            "end >= start",
        ),
        (
            "non-integer range",
            include_str!("fixtures/kotodama_integration/range_non_integer_args_rejected_01.ko"),
            "range(start, end)",
        ),
    ]);
}

#[test]
fn method_call_sugar_receiver_and_arg() {
    // a.method(b) sugar: receiver prepended as first arg
    let src =
        include_str!("fixtures/kotodama_integration/method_call_sugar_receiver_and_arg_01.ko");
    let code = ivm::KotodamaCompiler::new()
        .compile_source(src)
        .expect("compile method sugar");
    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&code).unwrap();
    common::select_kotodama_entrypoint(&mut vm, &code, "main");
    vm.run().expect("execute");
    assert_eq!(common::decode_i64_register(&vm, 10), 12);
}

#[test]
fn compile_and_run_modulo() {
    // Return a % b
    let src = "seiyaku Modulo { view fn main() -> int { return 17 % 5; } }";
    let code = Compiler::new().compile_source(src).expect("compile modulo");
    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&code).unwrap();
    common::select_kotodama_entrypoint(&mut vm, &code, "main");
    vm.run().expect("execute");
    assert_eq!(common::decode_i64_register(&vm, 10), 17 % 5);
}

#[test]
fn compile_poseidon2_and_assert_eq() {
    // Truncated scalar proof gadgets are internal VM operations.
    let src =
        "module Poseidon { fn f(int a, int b) { let h = crypto::poseidon2(left: a, right: b); } }";
    let error = Compiler::new()
        .compile_source(src)
        .expect_err("truncated Poseidon must not be a source API");
    assert!(error.contains("crypto::poseidon2"));

    // assert_eq succeeds without enabling ZK mode
    let src = "seiyaku Assertions { view fn pass() { test::assert_eq(actual: 1, expected: 1); } view fn fail() { test::assert_eq(actual: 1, expected: 2); } }";
    let (code, _manifest, report) = test_compiler()
        .compile_source_with_manifest_and_report(src)
        .expect("compile failed");

    let (meta, _) = parse_meta_offset(&code).unwrap();
    assert_eq!(meta.mode & 0x01, 0);

    let mut vm = ivm::IVM::new(u64::MAX);
    vm.load_program(&code).unwrap();
    select_test_entrypoint(&mut vm, &code, &report, "pass");
    vm.run().expect("assert_eq failed");

    // failing case
    let mut vm2 = ivm::IVM::new(u64::MAX);
    vm2.load_program(&code).unwrap();
    select_test_entrypoint(&mut vm2, &code, &report, "fail");
    let res = vm2.run();
    assert!(matches!(res, Err(ivm::VMError::AssertionFailed)));
}

#[test]
fn typed_json_access_spills_are_handled() {
    use ivm::kotodama::ir::Instr;
    use ivm::kotodama::regalloc;

    std::thread::Builder::new()
        .name("typed_json_access_spills".to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let build_src = |count: usize| {
                let mut src =
                    String::from("seiyaku JsonSpills {\nview fn main(Json j) -> int {\n");
                for i in 0..count {
                    let value = (i + 1) as i64;
                    src.push_str(&format!("  let v{i} = {value};\n"));
                }
                src.push_str("  let val = match j.get_int(Name::parse(\"value\")) { Option::some(value) => value, Option::none => 0 };\n");
                src.push_str("  let sum = ");
                for i in 0..count {
                    if i > 0 {
                        src.push_str(" + ");
                    }
                    src.push_str(&format!("v{i}"));
                }
                src.push_str(" + val;\n  return sum;\n}\n}\n");
                src
            };

            let src = build_src(32);
            let prog = parse(&src).expect("parse typed Json spill");
            let typed = analyze(&prog).expect("analyze typed Json spill");
            let ir = ivm::kotodama::ir::lower(&typed).expect("lower");
            let func = ir
                .functions
                .iter()
                .find(|f| f.name == "__entrypoint_impl__main")
                .expect("main implementation lowered");
            assert!(func.blocks.iter().any(|block| {
                block.instrs.iter().any(|instruction| {
                    matches!(
                        instruction,
                        Instr::JsonGetNumeric {
                            kind: ivm::kotodama::ir::WideNumericKind::Int,
                            ..
                        }
                    )
                })
            }));
            let alloc = regalloc::allocate(func);
            assert!(
                !alloc.stack.is_empty(),
                "fixture must compile typed Json access in a spilled stack frame"
            );
            Compiler::new()
                .compile_source(&src)
                .expect("compile typed Json spill");
        })
        .expect("spawn typed Json spill test")
        .join()
        .expect("typed Json spill test thread");
}

#[test]
fn compile_from_file() {
    let path = std::path::Path::new("tests/data/add.ko");
    let code = Compiler::new().compile_file(path).expect("compile failed");
    assert!(!code.is_empty());
}

#[test]
fn compile_complex_program() {
    let path = std::path::Path::new("tests/data/complex.ko");
    let code = Compiler::new().compile_file(path).expect("compile failed");
    let (meta, _) = parse_meta_offset(&code).unwrap();
    assert_eq!(meta.mode & ivm::ivm_mode::ZK, 0);
}

#[test]
fn parse_control_flow() {
    let path = std::path::Path::new("tests/data/control.ko");
    let src = std::fs::read_to_string(path).expect("read failed");
    let prog = parse(&src).expect("parse failed");
    let typed = analyze(&prog).expect("semantic analysis failed");
    let ir = ivm::kotodama::ir::lower(&typed).expect("lower");
    assert!(ir.functions[0].blocks.len() > 2);
}

#[test]
fn parse_amm_dex() {
    use std::path::Path;

    use ivm::kotodama::ir::{Instr, WideNumericKind};
    let path = Path::new("tests/data/amm.ko");
    let src = std::fs::read_to_string(path).expect("read failed");
    let prog = parse(&src).expect("parse failed");
    let typed = analyze(&prog).expect("semantic analysis failed");
    let ir = ivm::kotodama::ir::lower(&typed).expect("lower");
    let mut has_mul = false;
    let mut has_div = false;
    for function in &ir.functions {
        for block in &function.blocks {
            for instruction in &block.instrs {
                match instruction {
                    Instr::NumericBinary {
                        op: BinaryOp::Mul,
                        left_kind: WideNumericKind::Int,
                        right_kind: WideNumericKind::Int,
                        result_kind: WideNumericKind::Int,
                        ..
                    } => has_mul = true,
                    Instr::NumericBinary {
                        op: BinaryOp::Div,
                        left_kind: WideNumericKind::Int,
                        right_kind: WideNumericKind::Int,
                        result_kind: WideNumericKind::Int,
                        ..
                    } => has_div = true,
                    _ => {}
                }
            }
        }
    }
    assert!(has_mul && has_div);
}

#[test]
fn parse_dai_clone() {
    use std::path::Path;

    use ivm::kotodama::ir::{Instr, WideNumericKind};
    let path = Path::new("tests/data/dai.ko");
    let src = std::fs::read_to_string(path).expect("read failed");
    let prog = parse(&src).expect("parse failed");
    let typed = analyze(&prog).expect("semantic analysis failed");
    let ir = ivm::kotodama::ir::lower(&typed).expect("lower");
    let mut has_add = false;
    let mut has_sub = false;
    for function in &ir.functions {
        for block in &function.blocks {
            for instruction in &block.instrs {
                match instruction {
                    Instr::NumericBinary {
                        op: BinaryOp::Add,
                        left_kind: WideNumericKind::Quantity,
                        right_kind: WideNumericKind::Quantity,
                        result_kind: WideNumericKind::Quantity,
                        ..
                    } => has_add = true,
                    Instr::NumericBinary {
                        op: BinaryOp::Sub,
                        left_kind: WideNumericKind::Quantity,
                        right_kind: WideNumericKind::Quantity,
                        result_kind: WideNumericKind::Quantity,
                        ..
                    } => has_sub = true,
                    _ => {}
                }
            }
        }
    }
    assert!(has_add && has_sub);
}

#[test]
fn parse_mfc_example() {
    use std::path::Path;

    use ivm::kotodama::ir::{Instr, Terminator};
    let path = Path::new("tests/data/mfc.ko");
    let src = std::fs::read_to_string(path).expect("read failed");
    let prog = parse(&src).expect("parse failed");
    let typed = analyze(&prog).expect("semantic analysis failed");
    let ir = ivm::kotodama::ir::lower(&typed).expect("lower");
    let mut has_transfer = false;
    let mut has_branch = false;
    for block in &ir.functions[1].blocks {
        for instr in &block.instrs {
            if matches!(instr, Instr::TransferAsset { .. }) {
                has_transfer = true;
            }
        }
        if matches!(block.terminator, Terminator::Branch { .. }) {
            has_branch = true;
        }
    }
    let mut has_mint = false;
    let mut has_register = false;
    for instr in &ir.functions[2].blocks[0].instrs {
        if matches!(instr, Instr::MintAsset { .. }) {
            has_mint = true;
        }
        if matches!(instr, Instr::RegisterAsset { .. }) {
            has_register = true;
        }
    }
    assert!(has_transfer && has_branch && has_mint && has_register);
}

#[test]
fn compile_kotodama_samples_supported() {
    use std::path::Path;
    let compiler = test_compiler();
    let samples_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../kotodama_lang/src/samples");
    // Compile a curated subset of samples supported by the current compiler
    let files = [
        "asset_ops.ko",
        "mint_rose_trigger.ko",
        "query_assets_and_save_cursor.ko",
        "smart_contract_can_filter_queries.ko",
        "threshold_escrow.ko",
    ];
    for file in files {
        let src = std::fs::read_to_string(samples_dir.join(file)).expect("read failed");
        compiler
            .compile_source(&src)
            .unwrap_or_else(|e| panic!("compile failed for {file}: {e}"));
    }
}

#[test]
fn raw_axt_intrinsics_are_rejected() {
    use norito::to_bytes;

    let dsid = DataSpaceId::new(7);
    let desc = axt::AxtDescriptor {
        dsids: vec![dsid],
        touches: vec![axt::AxtTouchSpec {
            dsid,
            read: vec![],
            write: vec![],
        }],
    };
    let handle = axt::AssetHandle {
        scope: vec!["transfer".to_string()],
        subject: axt::HandleSubject {
            account: "sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV".to_string(),
            origin_dsid: Some(dsid),
        },
        budget: axt::HandleBudget {
            remaining: Quantity::from(10_u64),
            per_use: None,
        },
        handle_era: 1,
        sub_nonce: 2,
        group_binding: axt::GroupBinding {
            composability_group_id: vec![1, 2, 3],
            epoch_id: 3,
        },
        target_lane: LaneId::new(1),
        axt_binding: vec![0; 32],
        manifest_view_root: vec![0; 32],
        expiry_slot: 42,
        max_clock_skew_ms: Some(5),
    };
    let proof = axt::ProofBlob {
        payload: vec![1, 2, 3, 4],
        expiry_slot: None,
    };
    let desc_hex = hex(&to_bytes(&desc).expect("encode descriptor"));
    let handle_hex = hex(&to_bytes(&handle).expect("encode handle"));
    let proof_hex = hex(&to_bytes(&proof).expect("encode proof"));
    let src = format!(
        include_str!("fixtures/kotodama_integration/raw_axt_intrinsics_are_rejected_01.ko"),
        dsid = dsid,
        desc_hex = desc_hex,
        handle_hex = handle_hex,
        proof_hex = proof_hex
    );
    let error = test_compiler()
        .compile_source(&src)
        .expect_err("raw AXT pointer construction is not part of Kotodama V1");
    assert!(
        error.contains("axt_descriptor")
            || error.contains("AssetHandle")
            || error.contains("raw pointer")
            || error.contains("unknown"),
        "unexpected error: {error}"
    );
}
