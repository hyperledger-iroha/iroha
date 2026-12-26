//! Replay prepared calls against the actual IVM debit path.

use super::*;
use iroha_primitives::json::Json;
use ivm::{
    IVM, IVMHost, PreparedArgumentRecord, VMError,
    host::{DefaultHost, SyscallContext, SyscallQuote},
};
use kotodama_lang::compiler::Compiler;
use std::any::Any;

struct PreparedHost {
    arguments: PreparedArgumentRecord,
    host: DefaultHost,
}

impl IVMHost for PreparedHost {
    fn prepared_entrypoint_arguments(&self) -> Option<PreparedArgumentRecord> {
        Some(self.arguments.clone())
    }

    fn prepare_syscall(&self, number: u32, vm: SyscallQuote<'_>) -> Result<u64, VMError> {
        self.host.prepare_syscall(number, vm)
    }

    fn syscall(&mut self, number: u32, vm: &mut dyn SyscallContext) -> Result<u64, VMError> {
        self.host.syscall(number, vm)
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

fn run(source: &str, arguments: Option<Json>) -> (IVM, u64) {
    let image = Compiler::new().compile_source(source).unwrap();
    let entries = bounds(&image, Scope::Execution).unwrap();
    let bound = entries
        .iter()
        .find(|e| e.name == "run")
        .unwrap()
        .bound
        .unwrap_or_else(|e| panic!("{source}: {e}"));
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&image).unwrap();
    vm.select_entrypoint("run").unwrap();
    if let Some(json) = arguments {
        let artifact = verify_build_contract_artifact(&image).unwrap();
        let schema = artifact
            .contract_interface
            .entrypoints
            .iter()
            .find(|e| e.name == "run")
            .unwrap()
            .argument_schema
            .as_ref()
            .unwrap();
        let canonical =
            ivm_abi::arguments::encode_argument_record_from_json(schema, &json).unwrap();
        let arguments =
            ivm::prepare_argument_record_with_gas_limit(schema, canonical.into(), u64::MAX)
                .unwrap();
        arguments.precharge_vm(&mut vm).unwrap();
        vm.set_host(PreparedHost {
            arguments,
            host: DefaultHost::new(),
        });
    }
    let before = vm.remaining_gas();
    vm.run().unwrap_or_else(|e| panic!("{source}: {e:?}"));
    let actual = before - vm.remaining_gas();
    assert!(
        actual > 0 && actual <= bound,
        "{source}: {actual} spent, {bound} proved"
    );
    (vm, bound)
}

#[test]
fn gas_bound_covers_numeric_calls_sums_and_counted_loops() {
    let arithmetic = "seiyaku Twice { fn double(int x) -> int { x + x } view fn run(int left, int right) authorize(anyone) -> int { double(left) + double(right) } }";
    let args = || Some(Json::from(norito::json!({"left":"8","right":"3"})));
    let (vm, _) = run(arithmetic, args());
    let result = vm
        .validate_tlv(vm.public_call_result_word(0).unwrap())
        .unwrap();
    let value = iroha_primitives::numeric_abi::IntValueV1::decode_frame(result.payload).unwrap();
    assert_eq!(value.into_int().try_to_u64(), Some(22));
    for op in ["+", "-", "*", "/"] {
        let source = format!(
            "seiyaku MathOps {{ view fn run(decimal left, decimal right) authorize(anyone) -> decimal {{ left {op} right }} }}"
        );
        run(
            &source,
            Some(Json::from(norito::json!({"left":"12.5","right":"0.5"}))),
        );
    }
    run(
        "seiyaku Maybe { view fn run(int left) authorize(anyone) -> Option<int> { Option::some(left) } }",
        Some(Json::from(norito::json!({"left":"8"}))),
    );
    let repeat = "seiyaku Repeat { view fn run() authorize(anyone) -> int { var t = 0; for i in range(900) { t += i; } t } }";
    let (vm, long) = run(repeat, None);
    let result = vm
        .validate_tlv(vm.public_call_result_word(0).unwrap())
        .unwrap();
    let value = iroha_primitives::numeric_abi::IntValueV1::decode_frame(result.payload).unwrap();
    assert_eq!(value.into_int().try_to_u64(), Some(899 * 900 / 2));
    let (_, short) = run(&repeat.replace("900", "100"), None);
    assert!(long > short);
}

#[test]
fn range_proof_requires_the_checked_initialization_guard_and_unique_increment() {
    use ivm_abi::encoding::wide::{
        encode_branch, encode_jump, encode_literal, encode_ri, encode_scall,
    };
    use wide::{arithmetic::ADDI, memory::LDLIT};
    let code = [
        encode_literal(LDLIT, 24, 0),
        encode_ri(ADDI, 10, 24, 0),
        encode_literal(LDLIT, 11, 1),
        encode_scall(ivm::syscalls::SYSCALL_INT_LT),
        encode_branch(control::BEQ, 10, 0, 9),
        encode_ri(ADDI, 10, 24, 0),
        encode_literal(LDLIT, 11, 2),
        encode_ri(ADDI, 12, 0, 0),
        encode_ri(ADDI, 13, 0, 0),
        encode_ri(ADDI, 14, 0, 0),
        encode_scall(ivm::syscalls::SYSCALL_INT_ADD),
        encode_ri(ADDI, 24, 10, 0),
        encode_jump(control::JAL, 0, -11),
        encode_ri(control::JALR, 0, 1, 0),
    ];
    let check = |code: [u32; 14], limit: u64, other: Option<usize>| {
        let mut frames = vec![None; code.len()];
        frames[0] = Some(Ok(0));
        if let Some(entry) = other {
            frames[entry] = Some(Ok(0));
        }
        costs(
            &code.map(u32::to_le_bytes),
            &frames,
            Pricing::default(),
            &[Some(0), Some(limit), Some(1)],
        )[0]
    };
    let gas = check(code, 25, None).unwrap();
    assert!(gas > check(code, 0, None).unwrap());
    assert!(check(code, u64::MAX, None).is_err());
    for extra in 1..=12 {
        assert!(
            check(code, 25, Some(extra)).is_err(),
            "alternate entry at {extra}"
        );
    }
    for (pc, changed) in [
        (0, encode_literal(LDLIT, 24, 2)),
        (3, encode_scall(ivm::syscalls::SYSCALL_INT_LE)),
        (4, encode_branch(control::BNE, 10, 0, 9)),
        (5, encode_ri(ADDI, 10, 9, 0)),
        (6, encode_literal(LDLIT, 11, 0)),
        (9, encode_ri(ADDI, 14, 0, 1)),
        (10, encode_scall(ivm::syscalls::SYSCALL_INT_SUB)),
        (11, encode_ri(ADDI, 24, 10, 1)),
    ] {
        let mut mutation = code;
        mutation[pc] = changed;
        assert!(check(mutation, 25, None).is_err(), "mutation at pc {pc}");
    }
}

#[test]
fn scoped_transfer_prices_the_production_native_quote() {
    let source = "seiyaku Send { kotoage fn pay(AccountId src, AccountId dst, AssetDefinitionId coin, quantity amount) authorize(anyone) { ledger::asset::transfer(source: src, destination: dst, asset_definition: coin, amount: amount); } }";
    let image = Compiler::new().compile_source(source).unwrap();
    let report = GasReport::check(Some(&image), u64::MAX);
    assert!(report.passed(), "{report}");
    let mut json = norito::json!({"checkers":[],"proved":true});
    report.attach(&mut json).unwrap();
    let quote = json["checkers"][0]["native_transfer_gas"].as_u64().unwrap();
    assert_eq!(quote, gas::NATIVE_TRANSFER_GAS);
    assert!(
        json["checkers"][0]["entries"][0]["upper_bound"]
            .as_u64()
            .unwrap()
            > quote
    );
}

#[test]
fn returned_gas_requires_refunds_and_covers_state_replay_and_err() {
    let source = r"seiyaku Drain {
        state int pending;
        error enum E { Empty = 1 }
        #[verified] hajimari() ensures(pending == 2) { pending = 2; }
        #[verified] kotoage fn tick() authorize(anyone)
            requires(pending > 0, E::Empty)
            ensures(pending == old(pending) - 1)
        { pending -= 1; }
        view fn current() authorize(anyone) -> Result<int, E> {
            if pending == 0 { return Result::err(E::Empty); }
            Result::ok(pending)
        }
    }";
    let image = Compiler::new().compile_source(source).unwrap();
    assert!(!GasReport::check(Some(&image), u64::MAX).passed());
    let report = GasReport::check_returned(Some(&image), u64::MAX);
    assert!(report.passed(), "{report}");
    let mut json = norito::json!({"checkers":[],"proved":true});
    report.attach(&mut json).unwrap();
    let checker = &json["checkers"][0];
    assert_eq!(checker["name"].as_str(), Some("ivm-return-gas"));
    assert_eq!(checker["scope"].as_str(), Some("prepared_root_return"));
    assert_eq!(
        checker["outcomes"].as_str(),
        Some("normal_return_including_err")
    );
    assert_eq!(checker["state_value_codec_base"].as_u64(), Some(32));
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&image).unwrap();
    for entry in ["hajimari", "current", "tick", "tick", "current"] {
        vm.reset().unwrap();
        vm.select_entrypoint(entry).unwrap();
        let before = vm.remaining_gas();
        vm.run().unwrap_or_else(|e| panic!("{entry}: {e:?}"));
        vm.call_result_word_count().unwrap();
        let spent = before - vm.remaining_gas();
        let bound = report
            .entries
            .as_ref()
            .unwrap()
            .iter()
            .find(|e| e.name == entry)
            .unwrap()
            .bound
            .unwrap();
        assert!(
            spent > 0 && spent <= bound,
            "{entry}: {spent} exceeds {bound}"
        );
    }
    // Decoding absent state aborts with the entire reservation still debited.
    // The returned-only theorem must never authorize the all-outcomes check.
    let mut missing = IVM::new(u64::MAX);
    missing.load_program(&image).unwrap();
    missing.select_entrypoint("tick").unwrap();
    missing.run().expect_err("uninitialized state must trap");
    assert_eq!(missing.remaining_gas(), 0);
}

#[test]
fn state_codec_requires_a_dominating_literal_and_prices_each_layout() {
    use ivm::syscalls::*;
    use ivm_abi::{
        encoding::wide::{encode_literal, encode_ri, encode_scall},
        state_value::{StateValueNodeV1 as Node, StateValueSchemaV1 as Schema},
    };
    let schema = Schema {
        nodes: vec![Node::List {
            capacity: 4,
            element: Box::new(Schema {
                nodes: vec![Node::Option, Node::Unit],
            }),
        }],
    };
    let price =
        charges::state_codec_price(&ivm_abi::codec::encode_canonical_norito(&schema).unwrap())
            .unwrap();
    let prices = [None, Some(price)];
    let returned = Pricing {
        scope: Scope::Returned,
        codec_prices: &prices,
        ..Pricing::default()
    };
    let quote = |number, init, joins: [bool; 3], pricing| {
        let words = [
            init,
            encode_ri(wide::arithmetic::ADDI, 11, 0, 4),
            encode_scall(number),
        ];
        charges::quote(number, 2, &words.map(u32::to_le_bytes), &joins, pricing)
    };
    let schema = encode_literal(wide::memory::LDLIT, 10, 1);
    let missing = encode_literal(wide::memory::LDLIT, 10, 0);
    for number in [SYSCALL_STATE_VALUE_ENCODE, SYSCALL_STATE_VALUE_DECODE] {
        assert_eq!(quote(number, schema, [false; 3], returned), Ok(price));
        assert!(quote(number, schema, [false; 3], Pricing::default()).is_err());
        assert!(quote(number, schema, [false, true, false], returned).is_err());
        assert!(quote(number, schema, [false, false, true], returned).is_err());
        assert!(quote(number, missing, [false; 3], returned).is_err());
    }
    assert_eq!(
        quote(SYSCALL_STATE_GET, schema, [false; 3], returned),
        Ok(ivm::host::state_value_gas(
            STATE_MAX_PATH_FRAME_BYTES,
            STATE_MAX_VALUE_BYTES
        ))
    );
    assert!(quote(SYSCALL_CALL_CONTRACT, schema, [false; 3], returned).is_err());
    assert!(charges::state_codec_price(&[0]).is_none());
}

/// Measure the staged debit directly so a generous public-table allowance
/// cannot hide an underestimated numeric charge.
fn check_numeric(
    number: u32,
    expected: ivm::syscall_metering::SyscallCompletion,
    install: impl FnOnce(&mut IVM) -> Vec<u64>,
) {
    use ivm_abi::encoding::wide::{encode_halt, encode_scall};
    let code = [encode_scall(number), encode_halt()];
    let mut program = ivm::ProgramMetadata::default_for(1, 1, 1).encode();
    let mut scheduled = 0;
    for instruction in code {
        program.extend_from_slice(&instruction.to_le_bytes());
        scheduled += gas::cost_of(instruction).unwrap();
    }
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&program).unwrap();
    for (index, word) in install(&mut vm).into_iter().enumerate() {
        vm.set_register(10 + index, word);
    }
    let before = vm.remaining_gas();
    let result = vm.run();
    let staged = vm.last_staged_syscall_context().unwrap();
    assert_eq!(staged.syscall(), number);
    assert_eq!(
        staged.completion(),
        Some(expected),
        "{number:#x}: {result:?}"
    );
    assert_eq!(
        result.is_err(),
        expected == ivm::syscall_metering::SyscallCompletion::Trap
    );
    let price = charges::quote(number, 0, &[], &[], Pricing::default()).unwrap();
    assert!(
        staged.charged() <= price,
        "{number:#x}: {} > {price}",
        staged.charged()
    );
    assert!(
        before - vm.remaining_gas() <= scheduled + price,
        "{number:#x}"
    );
}

#[test]
fn numeric_prices_bound_every_shipping_v1_debit() {
    use ivm::{numeric::RoundingModeV1, syscall_metering::SyscallCompletion::Success, syscalls::*};
    use ivm_abi::numeric_tlv::{encode_decimal, encode_int, encode_quantity};
    for &number in abi_syscall_list()
        .iter()
        .filter(|&&n| is_numeric_v1_syscall(n))
    {
        check_numeric(number, Success, |vm| {
            let mut install = |bytes: Vec<u8>| vm.alloc_host_tlv(&bytes).unwrap();
            let int_eight = install(encode_int(&8_u64.into()).unwrap());
            let int_two = install(encode_int(&2_u64.into()).unwrap());
            let decimal_eight = install(encode_decimal(&"8".parse().unwrap()).unwrap());
            let decimal_two = install(encode_decimal(&"2".parse().unwrap()).unwrap());
            let quantity_eight = install(encode_quantity(&"8".parse().unwrap()).unwrap());
            let quantity_two = install(encode_quantity(&"2".parse().unwrap()).unwrap());
            let round = RoundingModeV1::NearestEven.tag();
            match number {
                SYSCALL_INT_FROM_I64 | SYSCALL_INT_FROM_U64 => vec![u64::MAX],
                SYSCALL_INT_TO_I64..=SYSCALL_INT_NEG
                | SYSCALL_INT_WRAP_NEG
                | SYSCALL_INT_ISQRT
                | SYSCALL_INT_ABS
                | SYSCALL_DECIMAL_FROM_INT
                | SYSCALL_QUANTITY_FROM_INT => vec![int_eight],
                SYSCALL_INT_ADD..=SYSCALL_INT_GE
                | SYSCALL_INT_WRAP_ADD..=SYSCALL_INT_WRAP_MUL
                | SYSCALL_INT_MIN..=SYSCALL_INT_MEAN => vec![int_eight, int_two],
                SYSCALL_DECIMAL_NEG
                | SYSCALL_QUANTITY_FROM_DECIMAL
                | SYSCALL_DECIMAL_TO_INT_EXACT
                | SYSCALL_DECIMAL_TO_INT_TRUNC => vec![decimal_eight],
                SYSCALL_DECIMAL_ADD..=SYSCALL_DECIMAL_DIV_EXACT
                | SYSCALL_DECIMAL_EQ..=SYSCALL_DECIMAL_GE => vec![decimal_eight, decimal_two],
                SYSCALL_DECIMAL_TO_INT_ROUND => vec![decimal_eight, 0, 0, round],
                SYSCALL_DECIMAL_DIV_ROUND => vec![decimal_eight, decimal_two, int_two, round],
                SYSCALL_DECIMAL_MUL_DIV_ROUND => {
                    vec![decimal_eight, decimal_two, decimal_two, int_two, round]
                }
                SYSCALL_QUANTITY_TO_DECIMAL => vec![quantity_eight],
                SYSCALL_QUANTITY_ADD
                | SYSCALL_QUANTITY_SUB
                | SYSCALL_QUANTITY_RATIO_EXACT
                | SYSCALL_QUANTITY_EQ..=SYSCALL_QUANTITY_GE => vec![quantity_eight, quantity_two],
                SYSCALL_QUANTITY_MUL_DECIMAL | SYSCALL_QUANTITY_DIV_DECIMAL_EXACT => {
                    vec![quantity_eight, decimal_two]
                }
                SYSCALL_QUANTITY_DIV_DECIMAL_ROUND => {
                    vec![quantity_eight, decimal_two, int_two, round]
                }
                SYSCALL_QUANTITY_RATIO_ROUND => vec![quantity_eight, quantity_two, int_two, round],
                SYSCALL_QUANTITY_MUL_DIV_ROUND => {
                    vec![quantity_eight, decimal_two, decimal_two, int_two, round]
                }
                _ => panic!("missing V1 staged gas replay for {number:#x}"),
            }
        });
    }
}

#[test]
fn numeric_prices_cover_maximum_width_normalization_and_partial_failure() {
    use iroha_primitives::{
        bigint::BigInt,
        numeric::{MAX_MANTISSA_BYTES, Numeric},
    };
    use ivm::{
        numeric::{NUMERIC_FAILURE_STATUS, RoundingModeV1},
        syscall_metering::SyscallCompletion::*,
        syscalls::*,
    };
    use ivm_abi::numeric_tlv::{encode_decimal, encode_int};
    let mut bytes = [u8::MAX; MAX_MANTISSA_BYTES];
    *bytes.last_mut().unwrap() = 0x7f;
    let max = BigInt::from_twos_bytes(&bytes).unwrap();
    for (number, expected) in [
        (SYSCALL_INT_ISQRT, Success),
        (SYSCALL_INT_MUL, Trap),
        (SYSCALL_INT_WRAP_MUL, Success),
        (SYSCALL_INT_DIV, Success),
    ] {
        check_numeric(number, expected, |vm| {
            let x = vm.alloc_host_tlv(&encode_int(&max).unwrap()).unwrap();
            if number == SYSCALL_INT_ISQRT {
                vec![x]
            } else {
                vec![x, x]
            }
        });
    }
    check_numeric(SYSCALL_INT_GCD, Success, |vm| {
        // Consecutive Fibonacci numbers exercise a long Euclidean chain.
        let (mut a, mut b) = (BigInt::from(1_u64), BigInt::from(1_u64));
        for _ in 0..730 {
            let next = a.checked_add(&b).unwrap();
            (a, b) = (b, next);
        }
        [b, a]
            .iter()
            .map(|x| vm.alloc_host_tlv(&encode_int(x).unwrap()).unwrap())
            .collect()
    });
    check_numeric(SYSCALL_DECIMAL_MUL_DIV_ROUND, Success, |vm| {
        let d = vm
            .alloc_host_tlv(&encode_decimal(&Numeric::new(max, 0)).unwrap())
            .unwrap();
        let small = vm
            .alloc_host_tlv(&encode_decimal(&Numeric::new(1, 28)).unwrap())
            .unwrap();
        let scale = vm
            .alloc_host_tlv(&encode_int(&28_u64.into()).unwrap())
            .unwrap();
        vec![d, small, small, scale, RoundingModeV1::NearestEven.tag()]
    });
    for (expected, mode) in [(Trap, 0), (RecoverableFailure, NUMERIC_FAILURE_STATUS)] {
        check_numeric(SYSCALL_DECIMAL_DIV_EXACT, expected, |vm| {
            let lhs = vm
                .alloc_host_tlv(&encode_decimal(&Numeric::new(1, 28)).unwrap())
                .unwrap();
            let rhs = vm
                .alloc_host_tlv(&encode_decimal(&Numeric::new(3, 0)).unwrap())
                .unwrap();
            vec![lhs, rhs, 0, 0, mode]
        });
    }
}
