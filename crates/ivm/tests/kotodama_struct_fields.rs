//! Kotodama structs: field access lowering via pointer-ABI to the mock ledger.
use crate::common;
use ivm::{
    IVM,
    mock_wsv::{AccountId, MockWorldStateView, PermissionToken, WsvHost},
};
use kotodama_lang::compiler::Compiler as KotodamaCompiler;
#[test]
fn struct_fields_lower_to_syscall_args() {
    let alice = AccountId::new(
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
            .parse()
            .expect("Alice's public key"),
    );
    let bob = AccountId::new(
        "ed012004FF5B81046DDCCF19E2E451C45DFB6F53759D4EB30FA2EFA807284D1CC33016"
            .parse()
            .expect("Bob's public key"),
    );
    // Define a struct with pointer-ABI fields and use it to call a builtin.
    let src = r#"
        seiyaku C { permission TransferDomain;
            struct TransferArgs { DomainId domain; AccountId to; }
            kotoage fn main() authorize(TransferDomain) {
                let args = TransferArgs {
                    domain: DomainId::parse("wonderland.universal"),
                    to: AccountId::parse("__BOB__"),
                };
                ledger::domain::transfer(source: context::authority(), domain: args.domain, destination: args.to);
            }
        }
    "#.replace("__BOB__", &bob.to_string());
    let prog = KotodamaCompiler::new()
        .compile_source(&src)
        .expect("compile kotodama");
    let mut wsv = MockWorldStateView::new();
    let wonderland =
        iroha_model_base::domain::DomainId::try_new("wonderland", "universal").expect("domain id");
    wsv.add_account_unchecked(alice.clone());
    wsv.add_account_unchecked(bob.clone());
    wsv.grant_permission(&alice, PermissionToken::RegisterDomain);
    assert!(wsv.register_domain(&alice, wonderland.clone()));
    let mut host = WsvHost::new_with_subject(wsv, alice.clone());
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&prog).expect("load");
    common::select_kotodama_entrypoint(&mut vm, &prog, "main");
    vm.run_with_host(&mut host)
        .expect("transfer domain via struct fields");
    assert!(!host.wsv.transfer_domain(&alice, &wonderland, alice.clone()));
    assert!(host.wsv.transfer_domain(&bob, &wonderland, alice));
}
