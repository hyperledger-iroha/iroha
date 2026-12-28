//! Private-function arguments keep their run-time value when another caller passes a literal.

use crate::common;
use iroha_primitives::json::Json;
use ivm::{
    IVM,
    mock_wsv::{AccountId, MockWorldStateView, WsvHost},
    pointer_abi::{PointerType, encode_tlv},
};
use kotodama_lang::compiler::Compiler as KotodamaCompiler;
use norito::json;
use std::{collections::BTreeMap, fmt::Write as _};

const CALLER: &str = "ed012059C8A4DA1EBB5380F74ABA51F502714652FDCCE9611FAFB9904E4A3C4D382774";
const LITERAL_ACCOUNT: &str =
    "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ";

fn caller() -> AccountId {
    AccountId::new(CALLER.parse().expect("sample public key"))
}

/// Compile a contract from declarations in the given order.
fn compile(declarations: &[&str]) -> Vec<u8> {
    let source = format!("seiyaku CallFacts {{\n{}\n}}", declarations.join("\n"));
    KotodamaCompiler::new()
        .compile_source(&source)
        .unwrap_or_else(|error| panic!("{error}\n{source}"))
}

/// Run one view with its argument record and decode the typed return.
fn call(program: &[u8], name: &str, arguments: json::Value) -> json::Value {
    let prepared = ivm::prepare_contract(program.to_vec().into()).expect("prepare contract");
    let entrypoint = prepared
        .contract_interface()
        .entrypoints
        .iter()
        .find(|entrypoint| entrypoint.name == name)
        .expect("declared entrypoint");
    let mut inputs = BTreeMap::new();
    if let Some(schema) = entrypoint.argument_schema.as_ref() {
        let record =
            ivm_abi::arguments::encode_argument_record_from_json(schema, &Json::from(arguments))
                .expect("encode argument record");
        inputs.insert(
            ivm_abi::arguments::ENTRYPOINT_ARGUMENT_RECORD_PUBLIC_INPUT_KEY
                .parse()
                .expect("argument record key"),
            encode_tlv(PointerType::NoritoBytes, &record).expect("argument record TLV"),
        );
    }
    let mut host =
        WsvHost::new_with_subject(MockWorldStateView::new(), caller()).with_public_inputs(inputs);
    let mut vm = IVM::new(10_000_000);
    vm.load_program(program).expect("load program");
    common::select_kotodama_entrypoint(&mut vm, program, name);
    vm.run_with_host(&mut host).expect("run view");
    let schema = entrypoint.return_schema.as_ref().expect("typed return");
    ivm::value_record::decode_entrypoint_return(&vm, schema).expect("decode return")
}

fn amount(value: u64) -> json::Value {
    json!({ "x": (value.to_string()) })
}

/// Every order of a short list.
fn orders<'a>(items: &[&'a str]) -> Vec<Vec<&'a str>> {
    if items.is_empty() {
        return vec![Vec::new()];
    }
    (0..items.len())
        .flat_map(|first| {
            let mut rest = items.to_vec();
            let head = rest.remove(first);
            orders(&rest).into_iter().map(move |mut order| {
                order.insert(0, head);
                order
            })
        })
        .collect()
}

/// Require the source results of `zero` and `any` in every declaration order.
fn check(declarations: &[&str], zero: u64, any: impl Fn(u64) -> u64) {
    for order in orders(declarations) {
        let program = compile(&order);
        assert_eq!(
            call(&program, "zero", json!({})),
            json!(zero.to_string()),
            "{order:?}"
        );
        assert_eq!(
            call(&program, "any", amount(40)),
            json!(any(40).to_string()),
            "{order:?}"
        );
    }
}

const ANY: &str = "view fn any(quantity x) authorize(anyone) -> quantity { return a(x); }";
const ZERO: &str = "view fn zero() authorize(anyone) -> quantity { return a(0); }";

#[test]
fn a_two_function_chain_uses_the_argument_of_each_caller() {
    check(
        &[
            ZERO,
            "fn a(quantity _ x) -> quantity { return b(x) + b(x); }",
            "fn b(quantity _ x) -> quantity { return x + 1; }",
            ANY,
        ],
        2,
        |x| 2 * (x + 1),
    );
}

#[test]
fn a_longer_chain_uses_the_argument_of_each_caller() {
    check(
        &[
            ZERO,
            "fn a(quantity _ x) -> quantity { return b(x) + b(x); }",
            "fn b(quantity _ x) -> quantity { return c(x) + c(x); }",
            "fn c(quantity _ x) -> quantity { return x + 1; }",
            ANY,
        ],
        4,
        |x| 4 * (x + 1),
    );
}

#[test]
fn a_diamond_uses_the_argument_of_each_caller() {
    check(
        &[
            "view fn zero() authorize(anyone) -> quantity { return a(0) + b(0); }",
            "fn a(quantity _ x) -> quantity { return c(x) + 1; }",
            "fn b(quantity _ x) -> quantity { return c(x) + 2; }",
            "fn c(quantity _ x) -> quantity { return x + 4; }",
            "view fn any(quantity x) authorize(anyone) -> quantity { return a(x) + b(x) + b(0); }",
        ],
        11,
        |x| (x + 5) + (x + 6) + 6,
    );
}

#[test]
fn a_function_reached_directly_and_through_another_keeps_both_arguments() {
    check(
        &[
            "view fn zero() authorize(anyone) -> quantity { return b(0) + a(0); }",
            "fn a(quantity _ x) -> quantity { return b(x) + b(x); }",
            "fn b(quantity _ x) -> quantity { return x + 1; }",
            ANY,
        ],
        3,
        |x| 2 * (x + 1),
    );
}

#[test]
fn branch_and_loop_joins_preserve_each_word_of_a_private_call() {
    // Swap the two loop-carried values an odd number of times. A sequential
    // copy in the back edge would incorrectly give both positions one value.
    for order in orders(&[
        "view fn fixed() authorize(anyone) -> quantity { return mix(0, 0, false); }",
        "fn pair(quantity _ x, quantity _ y) -> (quantity, quantity) { return (x + 1, y + 2); }",
        "fn mix(quantity _ x, quantity _ y, bool _ swap) -> quantity {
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
        }",
        "view fn dynamic(quantity x, quantity y, bool swap) authorize(anyone) -> quantity {
            return mix(x, y, swap);
        }",
    ]) {
        let program = compile(&order);
        assert_eq!(
            call(&program, "fixed", json!({})),
            json!("1212"),
            "{order:?}"
        );
        for (swap, expected) in [(false, "8689"), (true, "5956")] {
            let args = json!({ "x": "4", "y": "7", "swap": swap });
            assert_eq!(
                call(&program, "dynamic", args),
                json!(expected),
                "{order:?}"
            );
        }
    }
}

#[test]
fn a_private_list_argument_aliases_only_the_handle_selected_at_runtime() {
    for order in orders(&[
        "view fn fixed() authorize(anyone) -> int {
            let List<int, 1> own = [0];
            let List<int, 1> other = [3];
            return combine(own, other);
        }",
        "fn combine(List<int, 1> _ left, List<int, 1> _ right) -> int {
            var target = left;
            target.set(index: 0, value: left.get(0).unwrap_or(0) + 1);
            return left.get(0).unwrap_or(0) * 100 + right.get(0).unwrap_or(0);
        }",
        "view fn dynamic(int x, bool shared) authorize(anyone) -> int {
            let List<int, 1> source = [x];
            let List<int, 1> other = [3];
            let selected = if shared { source } else { other };
            return combine(source, selected);
        }",
    ]) {
        let program = compile(&order);
        assert_eq!(
            call(&program, "fixed", json!({})),
            json!("103"),
            "{order:?}"
        );
        for (shared, expected) in [(true, "505"), (false, "503")] {
            let args = json!({ "x": "4", "shared": shared });
            assert_eq!(
                call(&program, "dynamic", args),
                json!(expected),
                "{order:?}"
            );
        }
    }
}

#[test]
fn a_literal_caller_cannot_make_a_recursive_chain_compilable() {
    for order in orders(&[
        "view fn fixed() authorize(anyone) -> quantity { return left(0); }",
        "fn left(quantity _ x) -> quantity { return right(x); }",
        "fn right(quantity _ x) -> quantity { return left(x); }",
        "view fn dynamic(quantity x) authorize(anyone) -> quantity { return right(x); }",
    ]) {
        let source = format!("seiyaku CallFacts {{\n{}\n}}", order.join("\n"));
        let error = KotodamaCompiler::new()
            .compile_source(&source)
            .expect_err("the compiler must reject a recursive function cycle");
        assert!(
            error.contains("K2006") && error.contains("recursive function calls"),
            "{order:?}: {error}"
        );
    }
}

#[test]
fn an_account_check_sees_the_caller_and_not_a_literal_from_elsewhere() {
    let literal = format!(
        "view fn known() authorize(anyone) -> bool {{ return allowed(AccountId::parse(\"{LITERAL_ACCOUNT}\")); }}"
    );
    let is_known = format!(
        "fn is_known(AccountId _ who) -> bool {{ return who == AccountId::parse(\"{LITERAL_ACCOUNT}\"); }}"
    );
    for order in orders(&[
        &literal,
        "fn allowed(AccountId _ who) -> bool { return is_known(who) && is_known(who); }",
        &is_known,
        "view fn any(AccountId x) authorize(anyone) -> bool { return allowed(x); }",
    ]) {
        let program = compile(&order);
        assert_eq!(call(&program, "known", json!({})), json!(true), "{order:?}");
        for (account, expected) in [
            (LITERAL_ACCOUNT.to_owned(), true),
            (caller().to_string(), false),
        ] {
            assert_eq!(
                call(&program, "any", json!({ "x": account })),
                json!(expected),
                "{order:?}"
            );
        }
    }
}

/// One generated private function: a constant, and calls that pass a literal or its parameter.
struct Generated {
    constant: u64,
    calls: Vec<(usize, Option<u64>)>,
}

fn evaluate(functions: &[Generated], index: usize, x: u64) -> u64 {
    functions[index]
        .calls
        .iter()
        .map(|(callee, literal)| evaluate(functions, *callee, literal.unwrap_or(x)))
        .sum::<u64>()
        + x
        + functions[index].constant
}

#[test]
fn random_call_graphs_compute_the_source_result() {
    let mut state = 0xD1B5_4A32_D192_ED03_u64;
    let mut random = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state >> 33).expect("31 bits fit usize") % bound
    };
    for _ in 0..150 {
        let count = 2 + random(5);
        // Function `i` calls only later functions, so the graph has no cycle.
        let functions: Vec<_> = (0..count)
            .map(|caller| Generated {
                constant: 1 + random(9) as u64,
                calls: (0..random(4))
                    .filter(|_| caller + 1 < count)
                    .map(|_| {
                        let callee = caller + 1 + random(count - caller - 1);
                        (callee, (random(3) == 0).then(|| random(2) as u64))
                    })
                    .collect(),
            })
            .collect();
        let mut declarations: Vec<String> = functions
            .iter()
            .enumerate()
            .map(|(index, function)| {
                let mut body = format!("x + {}", function.constant);
                for (callee, literal) in &function.calls {
                    let argument = literal.map_or("x".to_owned(), |literal| literal.to_string());
                    write!(body, " + f{callee}({argument})").expect("write to a string");
                }
                format!("fn f{index}(quantity _ x) -> quantity {{ return {body}; }}")
            })
            .collect();
        declarations.push(
            "view fn zero() authorize(anyone) -> quantity { return f0(0) + f1(0); }".to_owned(),
        );
        declarations.push(
            "view fn any(quantity x) authorize(anyone) -> quantity { return f0(x) + f1(x); }"
                .to_owned(),
        );
        for index in (1..declarations.len()).rev() {
            declarations.swap(index, random(index + 1));
        }
        let order: Vec<&str> = declarations.iter().map(String::as_str).collect();
        let program = compile(&order);
        let result = |x| evaluate(&functions, 0, x) + evaluate(&functions, 1, x);
        assert_eq!(
            call(&program, "zero", json!({})),
            json!(result(0).to_string()),
            "{order:?}"
        );
        assert_eq!(
            call(&program, "any", amount(40)),
            json!(result(40).to_string()),
            "{order:?}"
        );
    }
}
