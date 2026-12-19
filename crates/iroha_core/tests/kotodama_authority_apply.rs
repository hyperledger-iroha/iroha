//! Verify that the compiled authority example queues the exact metadata write on CoreHost.

use iroha_core::smartcontracts::ivm::host::CoreHost;
use iroha_data_model::{isi::SetKeyValueBox, prelude::*};
use iroha_test_samples::{ALICE_ID, BOB_ID};
use ivm::IVM;
use kotodama_lang::compiler::Compiler;

#[test]
fn kotodama_set_account_detail_with_authority() {
    let bytes = Compiler::new()
        .compile_source(include_str!(
            "../../ivm/docs/examples/07_set_detail_authority.ko"
        ))
        .expect("compile authority example");
    let contract = ivm::prepare_contract(bytes.into()).expect("prepare authority example");
    for authority in [ALICE_ID.clone(), BOB_ID.clone()] {
        let mut host = CoreHost::new(authority.clone());
        let mut vm = IVM::new(5_000_000);
        vm.load_prepared(&contract).expect("load authority example");
        vm.select_entrypoint("write_cursor").expect("select writer");
        vm.run_with_host(&mut host).expect("run authority example");

        let queued = host.drain_instructions().expect("drain metadata write");
        assert_eq!(queued.len(), 1, "each invocation must queue its own write");
        let Some(SetKeyValueBox::Account(write)) =
            queued[0].as_any().downcast_ref::<SetKeyValueBox>()
        else {
            panic!("expected an account metadata write");
        };
        assert_eq!(write.object, authority);
        assert_eq!(write.key, "cursor".parse().unwrap());
        assert_eq!(
            write.value,
            Json::new(norito::json!({"cursor": 1u64, "query": "sc_dummy"}))
        );
        assert!(host.drain_instructions().unwrap().is_empty());
    }
}
