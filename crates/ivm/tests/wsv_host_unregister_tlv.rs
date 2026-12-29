use std::collections::HashMap;

use iroha_crypto::PublicKey;
use ivm::{
    IVM, Memory, PointerType,
    mock_wsv::{AssetDefinitionId, DomainId, MockWorldStateView, PermissionToken, WsvHost},
    syscalls,
};
mod common;
use common::{
    assemble_syscalls, make_account_norito_tlv, make_account_tlv, make_asset_definition_norito_tlv,
    make_quantity_tlv, make_tlv, test_account,
};

#[test]
fn unregister_flow_with_opaque_asset_definition_dependencies() {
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
    let rose: AssetDefinitionId =
        iroha_data_model::asset::AssetDefinitionId::derive_from_components(
            iroha_data_model::DomainId::try_new("wonder", "universal").unwrap(),
            "rose".parse().unwrap(),
        );

    let mut wsv = MockWorldStateView::new();
    wsv.add_account_unchecked(alice.clone());
    // Grant required permissions
    wsv.grant_permission(&alice, PermissionToken::RegisterDomain);
    wsv.grant_permission(&alice, PermissionToken::RegisterAccount);
    wsv.grant_permission(&alice, PermissionToken::RegisterAssetDefinition);
    wsv.grant_permission(&alice, PermissionToken::MintAsset(rose.clone()));
    wsv.grant_permission(&alice, PermissionToken::BurnAsset(rose.clone()));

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

    // Register asset def rose#wonder
    let ad = make_asset_definition_norito_tlv(&rose);
    vm.memory.preload_input(0, &ad).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    let prog_ad = assemble_syscalls(&[syscalls::SYSCALL_REGISTER_ASSET as u8]);
    vm.load_program(&prog_ad).unwrap();
    vm.run().expect("register asset def");

    // Mint 7 units of rose to bob
    let tlv_bob = make_account_tlv(&bob);
    let tlv_rose = make_asset_definition_norito_tlv(&rose);
    vm.memory.preload_input(0, &tlv_bob).expect("preload input");
    vm.memory
        .preload_input(tlv_bob.len() as u64 + 8, &tlv_rose)
        .expect("preload input");
    let tlv_amount = make_quantity_tlv(7_u64);
    let amount_offset = tlv_bob.len() as u64 + tlv_rose.len() as u64 + 16;
    vm.memory
        .preload_input(amount_offset, &tlv_amount)
        .expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    vm.set_register(11, Memory::INPUT_START + tlv_bob.len() as u64 + 8);
    vm.set_register(12, Memory::INPUT_START + amount_offset);
    let prog_mint = assemble_syscalls(&[syscalls::SYSCALL_MINT_ASSET as u8]);
    vm.load_program(&prog_mint).unwrap();
    vm.run().expect("mint asset");

    // Opaque canonical asset definition ids do not carry a domain projection,
    // so the domain can be unregistered even while the asset definition and its
    // balances still exist.
    let dom = make_tlv(PointerType::DomainId as u16, b"wonder");
    vm.memory.preload_input(0, &dom).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    let prog_udom = assemble_syscalls(&[syscalls::SYSCALL_UNREGISTER_DOMAIN as u8]);
    vm.load_program(&prog_udom).unwrap();
    vm.run().expect("unregister opaque domain");

    // Attempt to unregister asset def -> should fail (balances exist)
    let ad = make_asset_definition_norito_tlv(&rose);
    vm.memory.preload_input(0, &ad).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    let prog_uad = assemble_syscalls(&[syscalls::SYSCALL_UNREGISTER_ASSET as u8]);
    vm.load_program(&prog_uad).unwrap();
    assert!(matches!(vm.run(), Err(ivm::VMError::PermissionDenied)));

    // Burn 7 units from bob to clear balances
    let tlv_bob = make_account_tlv(&bob);
    let tlv_rose = make_asset_definition_norito_tlv(&rose);
    vm.memory.preload_input(0, &tlv_bob).expect("preload input");
    vm.memory
        .preload_input(tlv_bob.len() as u64 + 8, &tlv_rose)
        .expect("preload input");
    let tlv_amount = make_quantity_tlv(7_u64);
    let amount_offset = tlv_bob.len() as u64 + tlv_rose.len() as u64 + 16;
    vm.memory
        .preload_input(amount_offset, &tlv_amount)
        .expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    vm.set_register(11, Memory::INPUT_START + tlv_bob.len() as u64 + 8);
    vm.set_register(12, Memory::INPUT_START + amount_offset);
    let prog_burn = assemble_syscalls(&[syscalls::SYSCALL_BURN_ASSET as u8]);
    vm.load_program(&prog_burn).unwrap();
    vm.run().expect("burn asset");

    // Now unregister asset def -> success
    let ad = make_asset_definition_norito_tlv(&rose);
    vm.memory.preload_input(0, &ad).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    vm.load_program(&prog_uad).unwrap();
    vm.run().expect("unregister asset def");

    // Unregister account bob -> success
    let acc = make_account_tlv(&bob);
    vm.memory.preload_input(0, &acc).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    let prog_uacc = assemble_syscalls(&[syscalls::SYSCALL_UNREGISTER_ACCOUNT as u8]);
    vm.load_program(&prog_uacc).unwrap();
    vm.run().expect("unregister account");
}
