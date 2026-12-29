//! Regressions for durable `StateMap<Name, int>` runtime behavior.

use std::{collections::HashMap, str::FromStr};

use crate::common;
use iroha_crypto::PublicKey;
use iroha_data_model::prelude::AccountId;
use ivm::mock_wsv::{MockWorldStateView, WsvHost};
use ivm::{CoreHost, IVM, kotodama::compiler::Compiler as KotodamaCompiler};

fn run_program(src: &str) -> IVM {
    let code = KotodamaCompiler::new()
        .compile_source(src)
        .expect("compile kotodama");
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(CoreHost::new());
    vm.load_program(&code).expect("load program");
    common::select_kotodama_entrypoint(&mut vm, &code, "main");
    vm.run().expect("run program");
    vm
}

fn test_subject() -> AccountId {
    AccountId::new(
        PublicKey::from_str(
            "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03",
        )
        .expect("valid public key"),
    )
}

fn encoded_int_state_path(name: &str, key: i64) -> String {
    let key = ivm::numeric_tlv::encode_int(&iroha_primitives::bigint::BigInt::from_i128(
        i128::from(key),
    ))
    .expect("encode canonical StateMap int key");
    format!("{name}/{}", hex::encode(key))
}

fn run_program_with_wsv(src: &str, wsv: MockWorldStateView) -> (IVM, MockWorldStateView) {
    let code = KotodamaCompiler::new()
        .compile_source(src)
        .expect("compile kotodama");
    let subject = test_subject();
    let host = WsvHost::new_with_subject(wsv, subject, HashMap::new());
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(host);
    vm.load_program(&code).expect("load program");
    common::select_kotodama_entrypoint(&mut vm, &code, "main");
    vm.run().expect("run program");

    let wsv = {
        let host_any = vm.host_mut_any().expect("host available");
        let host = host_any.downcast_mut::<WsvHost>().expect("wsv host");
        host.wsv.clone()
    };

    (vm, wsv)
}

enum Register {
    Int(i64),
    Word(u64),
}

enum Case {
    Core(&'static str, Register),
    Across(&'static str, &'static str, Register),
    Mutation(&'static str, i64),
    CompileReject(&'static str),
}

fn assert_register(vm: &IVM, expected: Register, source: &str) {
    match expected {
        Register::Int(value) => {
            assert_eq!(common::decode_i64_register(vm, 10), value, "{source}");
        }
        Register::Word(value) => assert_eq!(vm.register(10), value, "{source}"),
    }
}

fn run_case(case: Case) {
    match case {
        Case::Core(source, expected) => assert_register(&run_program(source), expected, source),
        Case::Across(write, read, expected) => {
            let (_, wsv) = run_program_with_wsv(write, MockWorldStateView::new());
            assert_register(&run_program_with_wsv(read, wsv).0, expected, read);
        }
        Case::Mutation(source, returned) => {
            let (vm, wsv) = run_program_with_wsv(source, MockWorldStateView::new());
            assert_eq!(common::decode_i64_register(&vm, 10), returned, "{source}");
            let fallback_calls = wsv
                .sc_get(&encoded_int_state_path("FallbackCalls", 1))
                .expect("fallback must persist its observable state mutation");
            assert_eq!(
                common::decode_int_state_value(&fallback_calls),
                1,
                "{source}"
            );
        }
        Case::CompileReject(source) => {
            let error = KotodamaCompiler::new()
                .compile_source(source)
                .expect_err("unwrap_or must reject a fallback with a different aggregate shape");
            assert!(
                error.contains("unwrap_or")
                    || error.contains("type mismatch")
                    || error.contains("E_TYPE_ANNOTATION_MISMATCH"),
                "unexpected diagnostic: {error}"
            );
        }
    }
}

#[test]
fn durable_name_map_regressions() {
    let cases = [
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_roundtrip_read_after_write_01.ko"
            ),
            Register::Int(1),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_read_modify_write_roundtrip_01.ko"
            ),
            Register::Int(2),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_if_branch_reassignment_roundtrip_01.ko"
            ),
            Register::Int(1),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_roundtrip_through_name_parameter_01.ko"
            ),
            Register::Int(1),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_roundtrip_through_helper_01.ko"
            ),
            Register::Int(1),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_struct_value_roundtrip_through_helper_01.ko"
            ),
            Register::Int(42),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/missing_mixed_aggregate_option_uses_complete_helper_fallback_01.ko"
            ),
            Register::Word(1),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/present_mixed_aggregate_option_ignores_fallback_value_without_field_corruption_01.ko"
            ),
            Register::Word(1),
        ),
        Case::Mutation(
            include_str!(
                "fixtures/kotodama_state_name_map/mixed_aggregate_unwrap_or_remains_eager_on_the_present_arm_01.ko"
            ),
            7,
        ),
        Case::Mutation(
            include_str!(
                "fixtures/kotodama_state_name_map/mixed_aggregate_unwrap_or_evaluates_fallback_once_on_the_absent_arm_01.ko"
            ),
            11,
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/missing_nested_mixed_aggregate_option_preserves_every_fallback_word_01.ko"
            ),
            Register::Word(1),
        ),
        Case::CompileReject(include_str!(
            "fixtures/kotodama_state_name_map/aggregate_option_rejects_a_different_fallback_shape_01.ko"
        )),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_if_branch_roundtrip_through_name_parameter_01.ko"
            ),
            Register::Int(1),
        ),
        Case::Across(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_roundtrip_across_wsv_invocations_01.ko"
            ),
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_roundtrip_across_wsv_invocations_02.ko"
            ),
            Register::Int(1),
        ),
        Case::Across(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_aggregate_get_or_preserves_persisted_bounded_lists_01.ko"
            ),
            include_str!(
                "fixtures/kotodama_state_name_map/durable_aggregate_get_or_preserves_persisted_bounded_lists_02.ko"
            ),
            Register::Word(1),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_aggregate_ensure_preserves_existing_record_words_01.ko"
            ),
            Register::Word(1),
        ),
        Case::Across(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_if_branch_roundtrip_across_wsv_invocations_01.ko"
            ),
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_if_branch_roundtrip_across_wsv_invocations_02.ko"
            ),
            Register::Int(1),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_to_account_id_map_roundtrip_01.ko"
            ),
            Register::Word(1),
        ),
        Case::Across(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_to_account_id_map_roundtrip_across_wsv_invocations_01.ko"
            ),
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_to_account_id_map_roundtrip_across_wsv_invocations_02.ko"
            ),
            Register::Word(1),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_to_blob_map_write_from_json_hex_roundtrip_01.ko"
            ),
            Register::Word(1),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_key_survives_function_call_01.ko"
            ),
            Register::Int(1),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_branch_value_drives_following_state_set_01.ko"
            ),
            Register::Int(2),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_branch_value_survives_following_addition_01.ko"
            ),
            Register::Int(2),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_branch_value_survives_path_work_01.ko"
            ),
            Register::Int(1),
        ),
        Case::Core(
            include_str!(
                "fixtures/kotodama_state_name_map/durable_name_map_branch_value_survives_following_state_work_01.ko"
            ),
            Register::Int(2),
        ),
    ];

    for case in cases {
        run_case(case);
    }
}
