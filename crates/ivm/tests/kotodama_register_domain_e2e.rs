//! End-to-end canonical domain registration from a Kotodama contract.

use std::collections::HashMap;

use crate::common;
use common::account;
use ivm::{
    IVM, KotodamaCompiler,
    mock_wsv::{MockWorldStateView, PermissionToken, WsvHost},
};

#[test]
fn kotodama_register_domain_e2e() {
    // Compile a tiny Kotodama program that registers a domain via typed constructor.
    let src = r#"
        seiyaku RegisterDomain {
        kotoage fn main() authorize("RegisterDomain") {
            ledger::domain::register(DomainId::parse("e2e_domain.universal"));
        }
        }
    "#;
    let compiler = KotodamaCompiler::new();
    let program = compiler.compile_source(src).expect("compile kotodama");

    // Set up a mock WSV with an authority having RegisterDomain permission.
    let alice = account(
        "domain",
        "ed012059C8A4DA1EBB5380F74ABA51F502714652FDCCE9611FAFB9904E4A3C4D382774",
    );
    let mut wsv = MockWorldStateView::new();
    wsv.add_account_unchecked(alice.clone());
    wsv.grant_permission(&alice, PermissionToken::RegisterDomain);

    let host = WsvHost::new_with_subject(wsv, alice.clone(), HashMap::new());
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(host);

    // Load and run
    vm.load_program(&program).expect("load program");
    common::select_kotodama_entrypoint(&mut vm, &program, "main");
    // Place a small INPUT TLV buffer to satisfy any pointer-ABI publish needs.
    vm.memory.preload_input(0, &[]).expect("preload input");
    vm.run().expect("register_domain should succeed");
}
