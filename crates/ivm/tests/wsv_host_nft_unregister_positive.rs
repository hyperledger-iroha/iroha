use std::collections::HashMap;

use iroha_crypto::PublicKey;
use ivm::{
    IVM, Memory, PointerType,
    mock_wsv::{AccountId, DomainId, MockWorldStateView, WsvHost},
    syscalls,
};

use crate::common;
use common::{
    assemble_syscalls, make_account_norito_tlv, make_account_tlv, make_tlv, test_account,
};

#[test]
fn nft_burn_asset_then_unregister_account_succeeds() {
    // Caller starts as alice; later we switch caller to bob for the burn.
    let alice_domain: DomainId =
        iroha_data_model::DomainId::try_new("domain", "universal").unwrap();
    let bob_domain: DomainId = iroha_data_model::DomainId::try_new("wonder", "universal").unwrap();
    let alice_pk: PublicKey =
        "ed012059C8A4DA1EBB5380F74ABA51F502714652FDCCE9611FAFB9904E4A3C4D382774"
            .parse()
            .unwrap();
    let bob_pk: PublicKey =
        "ed01201509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4"
            .parse()
            .unwrap();
    let alice = test_account(alice_domain, alice_pk);
    let bob = test_account(bob_domain, bob_pk);
    let mut wsv = MockWorldStateView::new();
    wsv.add_account_unchecked(alice.clone());
    // Alice can register domain/account
    wsv.grant_permission(&alice, ivm::mock_wsv::PermissionToken::RegisterDomain);
    wsv.grant_permission(&alice, ivm::mock_wsv::PermissionToken::RegisterAccount);
    let host = WsvHost::new_with_subject(wsv, alice.clone(), HashMap::new());
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(host);

    // Register domain wonder
    let dom = make_tlv(PointerType::DomainId as u16, b"wonder");
    vm.memory.preload_input(0, &dom).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    let prog_dom = assemble_syscalls(&[syscalls::SYSCALL_REGISTER_DOMAIN as u8]);
    vm.load_program(&prog_dom).unwrap();
    vm.run().expect("register domain");

    // Register the recipient account
    let acc = make_account_norito_tlv(&bob);
    vm.memory.preload_input(0, &acc).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    let prog_acc = assemble_syscalls(&[syscalls::SYSCALL_REGISTER_ACCOUNT as u8]);
    vm.load_program(&prog_acc).unwrap();
    vm.run().expect("register account");

    // Mint NFT owned by bob
    let nft_id = b"rose:uuid:ok$wonder";
    let tlv_nft = make_tlv(PointerType::NftId as u16, nft_id);
    let tlv_owner = make_account_tlv(&bob);
    vm.memory.preload_input(0, &tlv_nft).expect("preload input");
    vm.memory
        .preload_input(tlv_nft.len() as u64 + 8, &tlv_owner)
        .expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    vm.set_register(11, Memory::INPUT_START + tlv_nft.len() as u64 + 8);
    let prog_nft = assemble_syscalls(&[syscalls::SYSCALL_NFT_MINT_ASSET as u8]);
    vm.load_program(&prog_nft).unwrap();
    vm.run().expect("mint nft");

    // Attempt to unregister bob: fails because NFT exists
    let acc = make_account_tlv(&bob);
    vm.memory.preload_input(0, &acc).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    let prog_uacc = assemble_syscalls(&[syscalls::SYSCALL_UNREGISTER_ACCOUNT as u8]);
    vm.load_program(&prog_uacc).unwrap();
    assert!(matches!(vm.run(), Err(ivm::VMError::PermissionDenied)));

    // Switch caller to bob to burn NFT
    if let Some(any) = vm.host_mut_any() {
        let host = any.downcast_mut::<WsvHost>().expect("downcast WsvHost");
        host.set_caller_subject(bob.clone());
    }

    // Burn NFT (owner=bob)
    let tlv_nft = make_tlv(PointerType::NftId as u16, nft_id);
    vm.memory.preload_input(0, &tlv_nft).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    let prog_burn = assemble_syscalls(&[syscalls::SYSCALL_NFT_BURN_ASSET as u8]);
    vm.load_program(&prog_burn).unwrap();
    vm.run().expect("burn nft");

    // Switch back to alice and unregister bob: should now succeed
    if let Some(any) = vm.host_mut_any() {
        let host = any.downcast_mut::<WsvHost>().expect("downcast WsvHost");
        host.set_caller_subject(alice.clone());
    }
    let acc = make_account_tlv(&bob);
    vm.memory.preload_input(0, &acc).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    vm.load_program(&prog_uacc).unwrap();
    vm.run().expect("unregister account after burning NFT");
}
