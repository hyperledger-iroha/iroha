use super::*;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_data_model::{
    account::{MultisigMember, MultisigPolicy},
    isi::CustomInstruction,
    role::{Role, RoleId},
};
#[test]
fn direct_multisig_signing_rejected_during_admission() {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let chain_id: ChainId = "multisig-direct-sign-guard".parse().unwrap();
    let signer_keypair = super::checked_routing_fixture_keypair(
        0xe7,
        iroha_crypto::Algorithm::Ed25519,
        "derive direct multisig fixture signer key",
    );
    let policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(signer_keypair.public_key().clone(), 1).unwrap()],
    )
    .unwrap();
    let multisig_id = AccountId::new_multisig(policy);
    let domain = Domain::new(domain_id.clone()).build(multisig_id.account());
    let multisig_account = Account::new(multisig_id.account().clone()).build(multisig_id.account());
    let world = World::with([domain], [multisig_account], []);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query_handle);
    let tx = TransactionBuilder::new(
        chain_id,
        multisig_id.clone().into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(Vec::new().into()))
    .sign(signer_keypair.private_key());
    let rejection = reject_direct_multisig_signing(&state, &tx);
    match rejection {
        Some(AcceptTransactionFail::SignatureVerification(fail)) => {
            assert_eq!(fail.code(), SignatureRejectionCode::UnsupportedAuthority);
        }
        other => panic!("expected multisig direct-sign rejection, got {other:?}"),
    }
}
#[test]
fn single_signatory_with_multisig_role_is_not_rejected() {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let chain_id: ChainId = "multisig-role-guard".parse().unwrap();
    let signer = super::checked_routing_fixture_keypair(
        0xe8,
        iroha_crypto::Algorithm::Ed25519,
        "derive multisig role fixture signer key",
    );
    let signatory_id = AccountId::new(signer.public_key().clone());
    let role_id: RoleId = "MULTISIG_SIGNATORY/test/0".parse().unwrap();
    let role =
        Role::new(role_id.clone(), signatory_id.clone().into()).build(signatory_id.account());
    let domain = Domain::new(domain_id.clone()).build(signatory_id.account());
    let account = Account::new(signatory_id.account().clone()).build(signatory_id.account());
    let mut world = World::with_assets_and_roles([domain], [account], [], [], [], [role]);
    world.grant_role_for_tests(signatory_id.clone().into(), role_id);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query_handle);
    let tx = TransactionBuilder::new(
        chain_id,
        signatory_id.clone().into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(Vec::new().into()))
    .sign(signer.private_key());
    let rejection = reject_direct_multisig_signing(&state, &tx);
    assert!(rejection.is_none());
}
#[test]
fn multisig_authority_with_custom_instruction_envelope_is_not_rejected() {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let chain_id: ChainId = "multisig-custom-envelope-guard".parse().unwrap();
    let signer_keypair = super::checked_routing_fixture_keypair(
        0xe9,
        iroha_crypto::Algorithm::Ed25519,
        "derive multisig custom-envelope fixture signer key",
    );
    let policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(signer_keypair.public_key().clone(), 1).unwrap()],
    )
    .unwrap();
    let multisig_id = AccountId::new_multisig(policy);
    let domain = Domain::new(domain_id.clone()).build(multisig_id.account());
    let multisig_account = Account::new(multisig_id.account().clone()).build(multisig_id.account());
    let world = World::with([domain], [multisig_account], []);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query_handle);
    let custom: InstructionBox = CustomInstruction::new("multisig-envelope").into();
    let tx = TransactionBuilder::new(
        chain_id,
        multisig_id.clone().into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(vec![custom].into()))
    .sign(signer_keypair.private_key());
    let rejection = reject_direct_multisig_signing(&state, &tx);
    assert!(rejection.is_none());
}
