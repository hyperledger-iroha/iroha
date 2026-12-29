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
    let entries = bounds(&image, Scope::Execution).unwrap().entries;
    let entry = entries.iter().find(|e| e.name == "run").unwrap();
    let preparation = entry.argument_record_upper_bound;
    assert_eq!(preparation > 0, arguments.is_some());
    let bound = entry.bound.unwrap_or_else(|e| panic!("{source}: {e}"));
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
        assert!((1..=preparation).contains(&(u64::MAX - vm.remaining_gas())));
        vm.set_host(PreparedHost {
            arguments,
            host: DefaultHost::new(),
        });
    }
    let before = vm.remaining_gas();
    vm.run().unwrap_or_else(|e| panic!("{source}: {e:?}"));
    vm.call_result_word_count()
        .expect("completed root invocation");
    let prepared = u64::MAX - before;
    let after = vm.remaining_gas();
    let actual = before
        .checked_sub(after)
        .expect("execution cannot mint gas");
    let total = u64::MAX - after;
    assert!(total <= preparation.checked_add(bound).unwrap());
    assert!(
        actual > 0 && actual <= bound,
        "{source}: {actual} spent, {bound} proved"
    );

    // This is a successful root return on the very image loaded above. Its net
    // charge can have a tighter bound than the all-outcomes execution charge.
    let returned = bounds(&image, Scope::Returned)
        .unwrap()
        .entries
        .into_iter()
        .find(|candidate| candidate.name == entry.name)
        .expect("missing normal-return bound for the selected entry");
    let net = returned
        .bound
        .unwrap_or_else(|error| panic!("{source}: normal return: {error}"));
    assert_eq!(returned.argument_record_upper_bound, preparation);
    let covers = |record: u64, execution: u64| {
        prepared <= record
            && actual <= execution
            && record
                .checked_add(execution)
                .is_some_and(|limit| total <= limit)
    };
    assert!(
        covers(returned.argument_record_upper_bound, net),
        "{source}: preparation {prepared}/{preparation}, net execution {actual}/{net}, total {total}"
    );
    // Moving one unit between the allowances preserves the total. Neither
    // preparation nor net execution may borrow slack from the other.
    assert!(covers(prepared, actual));
    assert!(!covers(prepared.checked_add(1).unwrap(), actual - 1));
    if prepared > 0 {
        assert!(!covers(prepared - 1, actual.checked_add(1).unwrap()));
    }
    (vm, bound)
}

#[test]
fn record_decoding_prices_reservations_but_value_helpers_require_a_refund() {
    use ivm::syscalls::*;
    let quote = |number, scope| {
        charges::quote(
            number,
            0,
            &[],
            &[],
            Pricing {
                scope,
                ..Pricing::default()
            },
        )
    };
    for scope in [Scope::Execution, Scope::Returned] {
        assert_eq!(quote(SYSCALL_DECODE_ARGUMENT_RECORD, scope), Ok(3_465_034));
    }
    for (number, maximum) in [
        (SYSCALL_BLOB_CONCAT, 32 + 2 * 1_048_537),
        (SYSCALL_UTF8_VALIDATE, 32 + 1_048_537),
        (SYSCALL_ZK_ROOTS_GET, 16 + 2 * maximum_envelope()),
        (SYSCALL_ZK_VOTE_GET_TALLY, 16 + 2 * maximum_envelope()),
    ] {
        assert!(quote(number, Scope::Execution).is_err());
        assert_eq!(quote(number, Scope::Returned), Ok(maximum));
    }
}

#[test]
fn forwarded_byte_prices_cover_all_operands_and_aliases() {
    use ivm::syscalls::*;
    let quote = |n| charges::quote(n, 0, &[], &[], Pricing::default()).unwrap();
    let bytes = maximum_envelope() * gas::SYSCALL_GAS_PER_BYTE;
    for number in [
        SYSCALL_SHA256_HASH,
        SYSCALL_SHA3_HASH,
        SYSCALL_BLAKE2B256_HASH,
        SYSCALL_KECCAK256_HASH,
        SYSCALL_IROHA_HASH,
        SYSCALL_SM3_HASH,
        SYSCALL_NORMALIZE_NORITO_BYTES,
    ] {
        assert_eq!(quote(number), gas::HOST_BYTE_GAS_BASE + bytes);
    }
    for (number, operands) in [
        (SYSCALL_VERIFY_SIGNATURE, 3),
        (SYSCALL_SM2_VERIFY, 4),
        (SYSCALL_SM4_GCM_SEAL, 2),
        (SYSCALL_SM4_GCM_OPEN, 2),
        (SYSCALL_SM4_CCM_SEAL, 2),
        (SYSCALL_SM4_CCM_OPEN, 2),
    ] {
        assert_eq!(quote(number), gas::HOST_VERIFY_GAS_BASE + operands * bytes);
    }
    assert_eq!(
        quote(SYSCALL_COMMIT_OUTPUT),
        gas::commit_output_gas(Memory::OUTPUT_SIZE)
    );
    assert_eq!(quote(SYSCALL_VRF_VERIFY), gas::vrf_verify_gas(1, 65536));
    assert_eq!(
        quote(SYSCALL_VRF_VERIFY_BATCH),
        gas::vrf_verify_gas(16, 65536)
    );
    run(
        r#"seiyaku Fingerprint {
        view fn run() authorize(anyone) -> bytes {
            crypto::iroha_hash(crypto::sha256(b"gas"))
        }
    }"#,
        None,
    );
}

#[test]
fn heap_bounds_distinguish_request_from_successful_extent() {
    use ivm::{encoding::wide::encode_ri, syscalls::*};
    let returned = Pricing {
        scope: Scope::Returned,
        ..Pricing::default()
    };
    for (number, base, unit, rate) in [
        (
            SYSCALL_ALLOC,
            gas::ALLOCATION_GAS_BASE,
            gas::ALLOCATION_GAS_WORD_BYTES,
            1,
        ),
        (
            SYSCALL_GROW_HEAP,
            gas::GROW_HEAP_GAS_BASE,
            gas::GROW_HEAP_PAGE_BYTES,
            gas::GROW_HEAP_GAS_PER_PAGE,
        ),
    ] {
        let unknown = |pricing| charges::quote(number, 0, &[], &[], pricing);
        assert!(unknown(Pricing::default()).is_err());
        assert_eq!(
            unknown(returned),
            Ok(base + rate * Memory::HEAP_MAX_SIZE.div_ceil(unit))
        );
        for extent in [0, 1, 8, 9, 4096, 4097] {
            let word = encode_ri(wide::arithmetic::ADDI, 10, 0, extent).to_le_bytes();
            let expected = base + rate * u64::try_from(extent).unwrap().div_ceil(unit);
            assert_eq!(
                charges::quote(number, 1, &[word], &[true, false], Pricing::default()),
                Ok(expected)
            );
            let mut vm = IVM::new(u64::MAX);
            vm.set_register(10, u64::try_from(extent).unwrap());
            assert_eq!(
                DefaultHost::new()
                    .prepare_syscall(number, vm.syscall_quote())
                    .unwrap(),
                expected
            );
        }
        // The VM quotes the entire request even if memory admission will trap.
        let word = encode_ri(wide::arithmetic::ADDI, 10, 0, -1).to_le_bytes();
        assert!(
            charges::quote(number, 1, &[word], &[true, false], Pricing::default()).unwrap()
                > unknown(returned).unwrap()
        );
    }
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
    assert_eq!(checker["max_argument_record_gas"].as_u64(), Some(3_465_034));
    assert_eq!(checker["value_utility_base"].as_u64(), Some(32));
    assert_eq!(checker["max_return_record_bytes"].as_u64(), Some(1_048_537));
    for entry in checker["entries"].as_array().unwrap() {
        assert_eq!(entry["argument_record_upper_bound"].as_u64(), Some(0));
    }
    assert_eq!(
        checker["pricing_hash"].as_str(),
        Some("8b95958a8e28ade84d985df643c26e888c577480b7fa0f4171ca5002257567e9")
    );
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
            .bounds
            .as_ref()
            .unwrap()
            .entries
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
fn bounded_pages_and_variable_sysvars_require_the_right_refund_scope() {
    use ivm::syscalls::*;
    let returned = Pricing {
        scope: Scope::Returned,
        ..Pricing::default()
    };
    let quote = |number, pricing| charges::quote(number, 0, &[], &[], pricing);
    for number in [
        SYSCALL_SYSVAR_CHAIN_ID,
        SYSCALL_SYSVAR_ENTRYPOINT,
        SYSCALL_STATE_SCAN,
    ] {
        assert!(quote(number, Pricing::default()).is_err());
        assert!(quote(number, returned).unwrap() >= gas::HOST_BYTE_GAS_BASE);
    }
    assert!(quote(SYSCALL_STATE_COUNT, returned).is_err());
    assert_eq!(
        quote(SYSCALL_STATE_MAP_KEY_AT, Pricing::default()),
        Ok(ivm::host::state_value_gas(
            STATE_MAP_MAX_PAGE_BYTES + STATE_MAP_MAX_BASE_FRAME_BYTES,
            STATE_MAP_MAX_KEY_BYTES
        ))
    );
    for found in [false, true] {
        assert!(
            quote(SYSCALL_VRF_EPOCH_SEED, Pricing::default()).unwrap()
                >= ivm::vrf::epoch_seed_gas(found)
        );
    }
    for source in [
        "seiyaku Events {
            event Batch { List<int, 3> items; int total; }
            kotoage fn announce(List<int, 3> items, int total) authorize(anyone) {
                emit Batch { items: items, total: total };
            }
        }",
        "seiyaku Ledger {
            state StateMap<AccountId, int> points;
            hajimari() {}
            view fn full() authorize(anyone) -> bool {
                let page = points.page(after: Option::none, limit: 1);
                page.next.is_some()
            }
        }",
    ] {
        let image = Compiler::new().compile_source(source).unwrap();
        assert!(!GasReport::check(Some(&image), u64::MAX).passed());
        let report = GasReport::check_returned(Some(&image), u64::MAX);
        assert!(report.passed(), "{report}");
        let maximum = report
            .bounds
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .map(|e| e.bound.unwrap())
            .max()
            .unwrap();
        assert!(GasReport::check_returned(Some(&image), maximum).passed());
        assert!(!GasReport::check_returned(Some(&image), maximum - 1).passed());
        if source.contains("limit: 1") {
            let larger = Compiler::new()
                .compile_source(&source.replace("limit: 1", "limit: 2"))
                .unwrap();
            let larger_report = GasReport::check_returned(Some(&larger), u64::MAX);
            assert!(larger_report.passed(), "{larger_report}");
            assert!(!GasReport::check_returned(Some(&larger), maximum).passed());
        }
    }
}

#[test]
fn every_emission_uses_the_largest_authenticated_declaration() {
    let small = "event Changed { bool flag; }";
    let large = "event Batch { List<int, 3> items; int total; }";
    let bound = |declarations: &str| {
        let source = format!(
            "seiyaku Events {{ {declarations}
                kotoage fn change(bool flag) authorize(anyone) {{
                    emit Changed {{ flag: flag }};
                }}
            }}"
        );
        let image = Compiler::new().compile_source(&source).unwrap();
        bounds(&image, Scope::Returned).unwrap().entries[0]
            .bound
            .unwrap()
    };
    let mixed = bound(&format!("{small} {large}"));
    assert_eq!(bound(&format!("{large} {small}")), mixed);
    assert!(mixed > bound(small));
}

#[test]
fn public_value_prices_include_capture_and_the_encoded_output() {
    use ivm::syscalls::*;
    use ivm_abi::{
        encoding::wide::{encode_literal, encode_ri, encode_scall},
        entrypoint::{
            EntrypointValueKindV1 as Kind, EntrypointValueTypeNodeV1 as Node,
            EntrypointValueTypeV1 as Schema,
        },
    };
    let schema = Schema {
        nodes: vec![Node::Leaf(Kind::Bool)],
    };
    let bytes = norito::encode_canonical(&schema).unwrap();
    let expected = 32 + 2 * bytes.len() as u64 + 2 * gas::HOST_SCHEMA_GAS_BASE + 1_048_537;
    let prices = [charges::value_codec_price(&bytes)];
    assert_eq!(prices, [Some(expected)]);
    assert!(charges::value_codec_price(&[0]).is_none());
    assert!(charges::value_codec_price(&vec![0; 65_537]).is_none());
    let returned = Pricing {
        scope: Scope::Returned,
        value_prices: &prices,
        ..Pricing::default()
    };
    for number in [SYSCALL_VALUE_ENCODE, SYSCALL_VALUE_TO_STRING] {
        let literal = encode_literal(wide::memory::LDLIT, 10, 0);
        let quote = |register, joined, pricing| {
            let words = [
                literal,
                encode_ri(wide::arithmetic::ADDI, register, 0, 1),
                encode_scall(number),
            ];
            charges::quote(
                number,
                2,
                &words.map(u32::to_le_bytes),
                &[false, joined, false],
                pricing,
            )
        };
        assert_eq!(quote(12, false, returned), Ok(expected));
        assert!(quote(12, true, returned).is_err());
        assert!(quote(10, false, returned).is_err());
        assert!(
            quote(
                12,
                false,
                Pricing {
                    scope: Scope::Execution,
                    ..returned
                }
            )
            .is_err()
        );
        assert!(
            quote(
                12,
                false,
                Pricing {
                    codec_prices: &prices,
                    value_prices: &[],
                    ..returned
                }
            )
            .is_err()
        );
        let mut vm = IVM::new(expected);
        let tlv = ivm_abi::pointer_abi::encode_tlv(ivm::PointerType::NoritoBytes, &bytes).unwrap();
        let pointer = vm.alloc_host_tlv(&tlv).unwrap();
        let table = vm.alloc_heap(8).unwrap();
        vm.store_u64(table, 1).unwrap();
        vm.set_register(10, pointer);
        vm.set_register(11, table);
        vm.set_register(12, 1);
        let actual = ivm::value_utilities::execute(number, &mut vm).unwrap();
        let output = vm.memory.validate_tlv(vm.register(10)).unwrap().payload;
        assert_eq!(actual, expected - 1_048_537 + output.len() as u64);
        assert!(actual <= expected);
    }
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

#[test]
fn counted_loop_in_a_private_call_prices_both_join_paths() {
    let source = r#"seiyaku Join {
        fn pair(quantity _ x, quantity _ y) -> (quantity, quantity) {
            return (x + 1, y + 2);
        }
        fn mix(quantity _ x, quantity _ y, bool _ swap) -> quantity {
            var left = if swap { y } else { x };
            var right = if swap { x } else { y };
            for index in range(3) {
                let saved = left;
                left = right;
                right = saved;
            }
            let distinct = pair(left, right);
            let repeated = pair(left, left);
            return distinct.0 * 1000 + distinct.1 * 100 + repeated.0 * 10 + repeated.1;
        }
        view fn run(quantity x, quantity y, bool swap) authorize(anyone) -> quantity {
            return mix(x, y, swap);
        }
    }"#;
    for (swap, expected) in [(false, "8689"), (true, "5956")] {
        let input = Json::from(norito::json!({"x":"4","y":"7","swap":swap}));
        let (vm, limit) = run(source, Some(input));
        let result = vm
            .validate_tlv(vm.public_call_result_word(0).unwrap())
            .unwrap();
        let value =
            iroha_primitives::numeric_abi::QuantityValueV1::decode_frame(result.payload).unwrap();
        assert_eq!(value.into_quantity().to_string(), expected);
        let image = Compiler::new().compile_source(source).unwrap();
        for scope in [Scope::Execution, Scope::Returned] {
            let bound = bounds(&image, scope).unwrap().entries[0].bound.unwrap();
            assert!(bound <= limit && bound > 0);
            assert!(GasReport::for_scope(Some(&image), bound, scope).passed());
            assert!(!GasReport::for_scope(Some(&image), bound - 1, scope).passed());
        }
    }
}

#[test]
fn counted_loop_allows_a_break_to_the_guard_exit() {
    let source = r#"seiyaku RangeFor {
        view fn run(int n) authorize(anyone) -> int {
            var acc = 0;
            for i in range(64) {
                if i >= n { break; }
                acc = acc + i;
            }
            return acc;
        }
    }"#;
    for (n, expected) in [
        ("-1", 0),
        ("0", 0),
        ("1", 0),
        ("2", 1),
        ("63", 1953),
        ("64", 2016),
        ("65", 2016),
    ] {
        let (vm, _) = run(source, Some(Json::from(norito::json!({"n":n}))));
        let result = vm
            .validate_tlv(vm.public_call_result_word(0).unwrap())
            .unwrap();
        let value =
            iroha_primitives::numeric_abi::IntValueV1::decode_frame(result.payload).unwrap();
        assert_eq!(value.into_int().try_to_u64(), Some(expected));
    }
}

#[test]
fn returned_map_sum_accounts_for_every_successful_integer_publication() {
    let contract = r#"seiyaku MapTakeTwo {
        state StateMap<int, int> Entries;
        view fn sum_two() authorize(anyone) -> int {
            var acc = 0;
            for (k, v) in Entries.take(2) {
                acc = acc + v;
            }
            return acc;
        }
    }"#;
    let image = Compiler::new().compile_source(contract).unwrap();
    assert!(!GasReport::check(Some(&image), u64::MAX).passed());
    let entries = bounds(&image, Scope::Returned).unwrap().entries;
    let limit = entries[0].bound.unwrap();
    assert!(limit > 0);
    assert!(GasReport::check_returned(Some(&image), limit).passed());
    assert!(!GasReport::check_returned(Some(&image), limit - 1).passed());
}

#[test]
fn counted_transfers_include_publication_and_the_native_charge_every_time() {
    let source = r#"seiyaku Payroll {
        kotoage fn pay(AccountId src, AccountId dst, AssetDefinitionId coin) authorize(anyone) {
            var quantity amount = 369;
            for _offset in range(64) {
                ledger::asset::transfer(source: src, destination: dst, asset_definition: coin, amount: amount);
                amount = amount + 1;
            }
        }
    }"#;
    let price = |source: &str| {
        let image = Compiler::new().compile_source(source).unwrap();
        let entries = bounds(&image, Scope::Execution).unwrap().entries;
        let cap = entries[0].bound.unwrap();
        assert!(GasReport::check(Some(&image), cap).passed());
        assert!(!GasReport::check(Some(&image), cap - 1).passed());
        cap
    };
    // One iteration pays for all five input publications, a transfer,
    // INT_LT, QUANTITY_ADD and INT_ADD, plus the 42 instruction charges.
    let iteration =
        79 + 5 * (16 + maximum_envelope()) + gas::NATIVE_TRANSFER_GAS + 2_044 + 21_668 + 2_116;
    assert_eq!(
        price(source),
        price(&source.replace("range(64)", "range(63)")) + iteration
    );
}

#[test]
fn subscription_documents_and_optional_effects_are_bounded_only_on_return() {
    let samples =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../kotodama_lang/src/samples");
    for (sample, limit) in [
        ("subscription_billing_trigger.to", 2_097_901),
        ("subscription_usage_recorder.to", 1_048_681),
    ] {
        let image = std::fs::read(samples.join(sample)).unwrap();
        // Both samples pay a frame of 20 and 21 for the instructions.
        // Reserving the remaining gas still precludes a peak bound.
        assert!(!GasReport::check(Some(&image), u64::MAX).passed());
        let result = bounds(&image, Scope::Returned).unwrap().entries;
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, "run");
        assert_eq!(result[0].bound, Ok(limit), "{sample}");
        assert!(GasReport::check_returned(Some(&image), limit).passed());
        assert!(!GasReport::check_returned(Some(&image), limit - 1).passed());
    }
}

#[test]
fn prepared_inputs_name_each_subscription_charge() {
    let inputs = gas::prepared::inputs();
    for pair in [
        ("native_unregister_gas", 150),
        ("native_set_kv_gas", 64),
        ("native_per_byte_json", 1),
        ("trigger_registration_surcharge", 50),
        ("max_json_bytes", 1_048_576),
    ] {
        assert!(inputs.contains(&pair), "missing {pair:?}");
    }
}

#[test]
fn fixed_context_replies_bound_the_preflight_and_the_return() {
    use ivm::syscalls::*;
    for number in [
        SYSCALL_GET_AUTHORITY,
        SYSCALL_SYSVAR_AUTHORITY,
        SYSCALL_SYSVAR_CONTRACT_SUBJECT,
        SYSCALL_SYSVAR_CONTRACT_ADDRESS,
    ] {
        for scope in [Scope::Execution, Scope::Returned] {
            let price = charges::quote(
                number,
                0,
                &[],
                &[],
                Pricing {
                    scope,
                    ..Pricing::default()
                },
            );
            assert_eq!(price, Ok(1_048_592), "{number:#x}");
        }
    }
    let source =
        "seiyaku Caller { view fn who() authorize(anyone) -> AccountId { context::authority() } }";
    let image = Compiler::new().compile_source(source).unwrap();
    let limit = bounds(&image, Scope::Execution).unwrap().entries[0]
        .bound
        .unwrap();
    assert!(GasReport::check(Some(&image), limit).passed());
    assert!(!GasReport::check(Some(&image), limit - 1).passed());
    assert!(GasReport::check_returned(Some(&image), limit).passed());
    assert!(!GasReport::check_returned(Some(&image), limit - 1).passed());
}
