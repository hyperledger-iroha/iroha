//! Private payments, signing keys and signed vault deposits on four validators of a bridge network.
//!
//! The test founds the network of the bridge trials with the private-payments recipe (`specs/sccp.md`
//! §4.14.8), without a source chain. An account registers a signing key, uses it on every validator
//! and pays a signed deposit into a contract, beside every refused variant. Two further accounts move
//! XOR into a private pool, pay with it and take it out. All validators then stop at once and start
//! again from their own storage, and the accounts do the same once more. It runs on request:
//!
//! ```text
//! cargo build -p irohad -p iroha_cli --bins
//! cargo test -p integration_tests --test signed_deposits -- --ignored --nocapture
//! ```

#[path = "support/contract_deployment.rs"]
mod contract_deployment;
#[path = "sccp_trial/payments.rs"]
mod payments;
#[path = "sccp_trial/rules.rs"]
mod rules;
#[allow(dead_code, reason = "this trial moves nothing over a bridge")]
mod sccp_trial;

use eyre::{Result, eyre};
use futures_util::future::try_join_all;
use integration_tests::{sandbox, sync::get_status_with_retry};
use iroha_test_network::{Network, init_instruction_registry};
use tokio::runtime::Runtime;

/// Stop all four validators at once and start them again from their own storage.
fn restart_all(network: &Network, runtime: &Runtime) -> Result<()> {
    let height = get_status_with_retry(&network.peer().client())?.blocks;
    runtime.block_on(async {
        network.shutdown().await;
        try_join_all(network.peers().iter().map(|peer| async move {
            let layers: Vec<_> = network.config_layers_for_peer(peer).collect();
            peer.start_checked(layers.iter(), None).await
        }))
        .await?;
        network.ensure_blocks(height).await?;
        Ok(())
    })
}

#[test]
#[ignore = "starts and restarts four validator processes"]
fn private_payments_and_both_rules_work_on_every_validator_and_after_a_restart() -> Result<()> {
    init_instruction_registry();
    // A signed genesis holds at most 11 batches, so the setup of both parts is one of them.
    let builder = sccp_trial::builder(Vec::new())?
        .with_genesis_post_bootstrap_isi([rules::genesis(), payments::genesis()].concat());
    let (network, runtime) = sandbox::start_network_blocking_or_skip(builder, "signed_deposits")?
        .ok_or_else(|| eyre!("this test needs four validator processes"))?;
    runtime.block_on(network.ensure_blocks(1))?;
    runtime.block_on(sccp_trial::check_founding(&network.peer().torii_url()))?;
    let directory = sccp_trial::directory("SIGNED_DEPOSITS_DIR", "signed-deposits")?;
    sccp_trial::record_selection(&directory, &network)?;
    let mut rules = rules::Rules::deploy(&network)?;
    let mut payments = payments::Payments::open(&network)?;
    rules.exercise(&network, &runtime)?;
    payments.exercise(&network)?;
    restart_all(&network, &runtime)?;
    rules.exercise(&network, &runtime)?;
    payments.exercise(&network)
}
