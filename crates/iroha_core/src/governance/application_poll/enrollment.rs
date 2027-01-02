//! Exercise real signed instruction boxes in both execution and public history.
use super::*;
use crate::{
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_data_model::{
    account::Account,
    isi::{Register, SetKeyValue},
    parameter::Parameter,
};
use iroha_primitives::json::Json;
use iroha_test_samples::ALICE_KEYPAIR;

#[test]
fn signed_application_enrollment_requires_one_instruction_and_replays_from_history() {
    let signer = &*ALICE_KEYPAIR;
    let account = AccountId::new(signer.public_key().clone());
    let setup = || {
        let mut config = TestChainConfig::new(World::new(), 1_000);
        let marker =
            crate::runtime::catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()
                .unwrap();
        config.genesis_parameters.push(Parameter::Custom(marker));
        config.genesis_parameters.push(test_stamp(22));
        config
            .genesis_instructions
            .push(Register::account(Account::new(account.clone())).into());
        CertifiedTestChain::start(config).unwrap()
    };
    let mut chain = setup();
    let network = chain.network_id();
    let entry = |seed: u8| {
        let mut payload = [seed; 208];
        payload[64..72].copy_from_slice(&1_700_000_u64.to_be_bytes());
        payload[72..80].copy_from_slice(&1_900_000_u64.to_be_bytes());
        let (session, _, _, commitment) = registration(&network, &payload);
        let instruction = SetKeyValue::account(
            account.clone(),
            ENROLL.parse().unwrap(),
            Json::new(hex::encode(payload)),
        );
        (session, commitment, instruction)
    };

    // Distinct sessions can both accept this account. Only the enclosing
    // transaction shape makes this pair invalid, not a duplicate seat.
    let (first, commitment, first_entry) = entry(1);
    let (second, _, second_entry) = entry(2);
    assert_ne!(first, second);
    let pair = chain.sign(
        signer,
        [first_entry.clone().into(), second_entry.into()],
        2_000,
    );
    assert_eq!(chain.commit(vec![pair]), [false]);
    {
        let block = chain.committed(chain.height());
        let input = block.block().network_entrypoint_at(0).unwrap();
        let world = chain.state().world_view();
        for session in [first, second] {
            assert_eq!(history::registered(input, &network, session), None);
            assert!(world.smart_contract_state().get(&key(&session)).is_none());
        }
    }

    let single = chain.sign(signer, [first_entry.into()], 3_000);
    use iroha_data_model::transaction::{
        TransactionEntrypoint,
        signed::{SealedTransactionReveal, compute_sealed_transaction_commitment},
    };
    let salt = [0x51; 32];
    let hash = compute_sealed_transaction_commitment(&network, &single, salt, 100);
    let reveal = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
        hash,
        single.clone(),
        salt,
    ));
    assert_eq!(
        history::registered(&reveal, &network, first),
        Some(norito::json::Value::String(hex::encode(commitment)))
    );
    assert_eq!(chain.commit(vec![single]), [true]);
    let block = chain.committed(chain.height());
    let input = block.block().network_entrypoint_at(0).unwrap();
    assert_eq!(
        history::registered(input, &network, first),
        Some(norito::json::Value::String(hex::encode(commitment)))
    );
    assert_eq!(history::registered(input, &network, second), None);
    let world = chain.state().world_view();
    let bytes = world.smart_contract_state().get(&key(&first)).unwrap();
    let poll = Poll::decode(first, bytes).unwrap();
    assert_eq!(poll.list(), vec![commitment]);
    assert!(world.smart_contract_state().get(&key(&second)).is_none());
    assert_eq!(counter(&world, &path("next")), Ok(1));
    drop(world);
    let mut restarted = setup();
    restarted.replay_from(&chain).unwrap();
    assert_eq!(
        counter(&restarted.state().world_view(), &path("next")),
        Ok(1)
    );
    let a = restarted.sign(signer, [entry(2).2.into()], 4_000);
    let b = restarted.sign(signer, [entry(3).2.into()], 4_001);
    assert_eq!(restarted.commit(vec![a, b]), [true, true]);
    assert_eq!(
        counter(&restarted.state().world_view(), &path("next")),
        Ok(3)
    );
}
