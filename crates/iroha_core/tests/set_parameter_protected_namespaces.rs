//! `SetParameter` commits `gov_protected_namespaces` only when its readers can decode it.

use iroha_core::{
    smartcontracts::code::{ProtectedContractNamespacesError, protected_contract_namespaces},
    state::{World, WorldReadOnly},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_data_model::{
    parameter::{CustomParameter, CustomParameterId, Parameter},
    prelude::*,
};
use iroha_executor_data_model::permission::parameter::CanSetParameters;
use iroha_model_base::name::Name;
use iroha_primitives::json::Json;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

fn policy(payload: Json) -> Parameter {
    let name: Name = "gov_protected_namespaces".parse().expect("parameter name");
    Parameter::Custom(CustomParameter::new(CustomParameterId::new(name), payload))
}

fn world() -> World {
    World::with(
        std::iter::empty::<Domain>(),
        [Account::new(ALICE_ID.clone()).build(&ALICE_ID)],
        std::iter::empty::<AssetDefinition>(),
    )
}

fn committed(chain: &CertifiedTestChain) -> Option<Vec<String>> {
    protected_contract_namespaces(chain.state().view().world().parameters())
        .expect("a committed list is always readable")
}

#[test]
fn a_malformed_list_is_refused_and_the_committed_one_stays() {
    let mut chain =
        CertifiedTestChain::start(TestChainConfig::new(world(), 1_000)).expect("certified chain");
    let mut now_ms = 1_010;
    chain.setup_world_at(now_ms, |tx| {
        tx.world
            .add_account_permission(&ALICE_ID, CanSetParameters.into());
    });
    let mut submit = |chain: &mut CertifiedTestChain, payload: Json| {
        let instruction = SetParameter::new(policy(payload)).into();
        let transaction = chain.sign(&ALICE_KEYPAIR, [instruction], now_ms);
        let applied = chain.commit_at(now_ms, vec![transaction]);
        now_ms += 10;
        applied == [true]
    };

    assert!(submit(&mut chain, Json::new(vec!["apps".to_owned()])));
    for malformed in [
        Json::new("apps"),
        Json::new(vec![String::new()]),
        Json::new(vec!["two words".to_owned()]),
        Json::new(vec!["apps".to_owned(), "apps".to_owned()]),
    ] {
        assert!(!submit(&mut chain, malformed));
        assert_eq!(committed(&chain), Some(vec!["apps".to_owned()]));
    }
    assert!(submit(&mut chain, Json::new(Vec::<String>::new())));
    assert_eq!(committed(&chain), Some(Vec::new()));
}

#[test]
fn a_genesis_with_a_malformed_list_does_not_start() {
    let mut config = TestChainConfig::new(world(), 1_000);
    config.genesis_parameters.push(policy(Json::new("apps")));
    let Err(failure) = CertifiedTestChain::start(config) else {
        panic!("genesis committed a list that no reader accepts");
    };
    let failure = format!("{failure:?}");
    let reason = ProtectedContractNamespacesError::InvalidPayload.to_string();
    assert!(
        failure.contains(&reason),
        "genesis failed for another reason: {failure}"
    );

    let mut config = TestChainConfig::new(world(), 1_000);
    config
        .genesis_parameters
        .push(policy(Json::new(vec!["apps".to_owned()])));
    let chain = CertifiedTestChain::start(config).expect("a valid list starts");
    assert_eq!(committed(&chain), Some(vec!["apps".to_owned()]));
}
