use std::collections::HashMap;

use ivm::{
    IVM, Memory, PointerType,
    mock_wsv::{AccountId, MockWorldStateView, PermissionToken, WsvHost},
    syscalls,
};

use crate::common;
use common::account;
use common::{assemble_syscalls, make_tlv};

#[test]
fn bare_domain_tlv_payload_defaults_to_universal_dataspace() {
    let payload = common::payload_for_type(PointerType::DomainId, b"wonder");
    let domain: iroha_data_model::DomainId =
        norito::decode_from_bytes(&payload).expect("decode DomainId payload");
    assert_eq!(domain.to_string(), "wonder.universal");
}

#[test]
fn register_domain_with_permission_via_tlv() {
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

    let dom = make_tlv(PointerType::DomainId as u16, b"new_domain");
    vm.memory.preload_input(0, &dom).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    let prog = assemble_syscalls(&[syscalls::SYSCALL_REGISTER_DOMAIN as u8]);
    vm.load_program(&prog).unwrap();
    vm.run()
        .expect("register_domain should succeed with permission");
}

#[test]
fn register_domain_without_permission_rejected() {
    let alice = account(
        "domain",
        "ed012059C8A4DA1EBB5380F74ABA51F502714652FDCCE9611FAFB9904E4A3C4D382774",
    );
    let mut wsv = MockWorldStateView::new();
    wsv.add_account_unchecked(alice.clone());

    let host = WsvHost::new_with_subject(wsv, alice.clone(), HashMap::new());
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(host);

    let dom = make_tlv(PointerType::DomainId as u16, b"no_perm_domain");
    vm.memory.preload_input(0, &dom).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    let prog = assemble_syscalls(&[syscalls::SYSCALL_REGISTER_DOMAIN as u8]);
    vm.load_program(&prog).unwrap();
    assert!(matches!(vm.run(), Err(ivm::VMError::PermissionDenied)));
}
