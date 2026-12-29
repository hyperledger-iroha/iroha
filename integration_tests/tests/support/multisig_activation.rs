//! A signed registration and its independently observed state on the activated child root.

use std::num::NonZeroU64;

use eyre::{Result, ensure};
use iroha::{blocking::Client, client::MultisigSpecRequest};
use iroha_data_model::{
    account::{AccountId, MultisigMember, MultisigPolicy},
    prelude::{FindAccountById, Identifiable as _},
};
use iroha_executor_data_model::isi::multisig::{MultisigRegister, MultisigSpec};
use iroha_test_network::Network;
use iroha_test_samples::{ALICE_KEYPAIR, BOB_KEYPAIR};

/// Register a one-of-two policy and return the block height all four validators applied.
pub(super) fn exercise(network: &Network, client: &Client) -> Result<u64> {
    // A private root with implicit receipt requires two distinct members, even at threshold one.
    let alice = MultisigMember::new(ALICE_KEYPAIR.public_key().clone(), 1)?;
    let bob = MultisigMember::new(BOB_KEYPAIR.public_key().clone(), 1)?;
    let policy = MultisigPolicy::new(1, vec![alice, bob])?;
    let expected = AccountId::new_multisig(policy.clone());
    let spec = MultisigSpec::new(policy, NonZeroU64::new(60_000).unwrap());
    let registration = MultisigRegister::from_spec(None, spec.clone());
    ensure!(
        registration.account == expected,
        "registration names another controller"
    );
    let previous_height = super::harness::tip(client)?;
    let hash = client.submit(registration, super::fee())?;
    let height = super::applied_on_every_validator(network, hash)?;
    ensure!(
        height > previous_height,
        "registration did not advance the chain"
    );
    let request = MultisigSpecRequest {
        multisig_account_id: Some(expected.clone()),
        multisig_account_alias: None,
    };
    let validators = network.validators();
    ensure!(
        validators.len() == 4,
        "four validator observations are required"
    );
    for (index, peer) in validators.iter().enumerate() {
        let reader = peer.client();
        let account = reader
            .client()
            .query_single(FindAccountById::new(expected.clone()))?;
        ensure!(
            account.id() == &expected,
            "validator {index} returned another account controller"
        );
        let observed = reader.client().post_multisig_spec(&request)?;
        ensure!(
            observed.resolved_multisig_account_id == expected && observed.spec == spec,
            "validator {index} returned another multisig policy"
        );
    }
    eprintln!(
        "CHILD_MULTISIG_REGISTERED tx={hash} account={expected} height={height} validators=4"
    );
    Ok(height)
}
