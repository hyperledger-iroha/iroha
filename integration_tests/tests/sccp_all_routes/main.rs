//! XOR to TON, Solana and Ethereum and back, and KUSD to TON and back, on one network of four
//! validators.
//!
//! The test founds the network of the private-payments recipe (`specs/sccp.md` §4.14.8) once and hands
//! it to `all_routes.mjs` next to this file. That script gives every route a user of its own and runs
//! the driver of each route at the same time, so the routes share the validators, their light
//! clients, one operator and one change of the validator generation, as they do on Taira. For some
//! minutes no validator reaches Solana. TON and Sepolia transfers have to finish meanwhile, and the
//! Solana route has to return on the same validators.
//!
//! Before the first and after the last transfer, a further account registers a signing key, signs
//! requests with it and pays one signed deposit into a contract, and two others move XOR into a
//! private pool, pay with it and take it out.
//!
//! `the_founding_serves_every_route` runs the same script on the network as Taira is founded: its
//! validators vote with ML-DSA-65 and certify for the other chains with the BLS keys of their seats,
//! every transaction pays the fees of the founding, and the relayers bring the burns back. It has no
//! signing keys, deposits and private payments.
//!
//! The drivers of Solana and Ethereum are those of `sccp_solana` and `sccp_sepolia` and need what
//! those tests need. The driver of TON and its stand-in for the TON testnet belong to the TONSWAP
//! repository: `SCCP_TON_LITESERVER` (`<ip>:<port>:<base64 key>`) names the running stand-in and
//! `SCCP_TON_DRIVER` the command that takes the directory of the network and moves value during the
//! outage as `all_routes.mjs` describes. It runs on request:
//!
//! ```text
//! cargo build -p irohad -p iroha_cli --bins
//! SCCP_TON_LITESERVER=<liteserver> SCCP_TON_DRIVER=<command> SCCP_NODE_ROOT=<package.json> \
//!   cargo test -p integration_tests --test sccp_all_routes -- --ignored --nocapture
//! ```

#[path = "../sccp_sepolia/beacon.rs"]
mod beacon;
#[path = "../support/contract_deployment.rs"]
mod contract_deployment;
#[path = "../sccp_trial/payments.rs"]
mod payments;
#[path = "../sccp_trial/rules.rs"]
mod rules;
#[path = "../sccp_trial/mod.rs"]
mod sccp_trial;

use std::path::PathBuf;

use eyre::{Result, WrapErr as _, eyre};
use integration_tests::sandbox;
use iroha_test_network::{Network, init_instruction_registry};
use tokio::runtime::Runtime;

/// The stand-ins for the other chains, by the addresses that a network needs before they start.
struct Trial {
    directory: PathBuf,
    endpoints: sccp_trial::Endpoints,
    facts: norito::json::Map,
}

impl Trial {
    fn new() -> Result<Self> {
        init_instruction_registry();
        let directory = sccp_trial::directory("SCCP_ALL_ROUTES_DIR", "sccp-all-routes")?;
        let liteserver = std::env::var("SCCP_TON_LITESERVER").wrap_err("SCCP_TON_LITESERVER")?;
        let solana_rpc = sccp_trial::future_server()?;
        let evm = sccp_trial::future_server()?;
        let endpoints = vec![
            ("ton_testnet_liteservers", vec![liteserver]),
            ("solana_testnet", vec![solana_rpc.clone()]),
            ("ethereum_sepolia_beacon", vec![beacon::serve_beacon(&evm)?]),
            ("ethereum_sepolia_execution", vec![evm.clone()]),
        ];
        let mut facts = sccp_trial::kusd();
        facts.insert("solana_rpc".into(), solana_rpc.into());
        facts.insert("evm".into(), evm.into());
        facts.insert("confirmed".into(), true.into());
        Ok(Self {
            directory,
            endpoints,
            facts,
        })
    }

    /// Hand `network` to the script, which drives every route.
    fn run(mut self, network: &Network, runtime: &Runtime) -> Result<()> {
        let restarts = sccp_trial::serve_restarts(network, runtime.handle().clone())?;
        self.facts.insert("restart".into(), restarts.into());
        sccp_trial::run(
            &self.directory,
            network,
            &self.endpoints,
            self.facts,
            "integration_tests/tests/sccp_all_routes/all_routes.mjs",
        )
    }
}

#[test]
#[ignore = "needs a stand-in for each of the three chains and takes about 90 minutes"]
fn xor_and_kusd_move_on_every_route_of_one_network() -> Result<()> {
    let trial = Trial::new()?;
    // A signed genesis holds at most 11 batches, so the setup of all parts is one of them.
    let setup = [
        sccp_trial::funds(50_000),
        rules::genesis(),
        payments::genesis(),
    ]
    .concat();
    let builder =
        sccp_trial::builder(trial.endpoints.clone())?.with_genesis_post_bootstrap_isi(setup);
    let (network, runtime) = sandbox::start_network_blocking_or_skip(builder, "every_sccp_route")?
        .ok_or_else(|| eyre!("this test needs four validator processes"))?;
    runtime.block_on(network.ensure_blocks(1))?;
    runtime.block_on(sccp_trial::check_founding(&network.peer().torii_url()))?;
    let mut rules = rules::Rules::deploy(&network)?;
    rules.exercise(&network, &runtime)?;
    let mut payments = payments::Payments::open(&network)?;
    payments.exercise(&network)?;
    trial.run(&network, &runtime)?;
    rules.exercise(&network, &runtime)?;
    payments.exercise(&network)
}

#[test]
#[ignore = "needs a stand-in for each of the three chains and takes about two hours"]
fn the_founding_serves_every_route() -> Result<()> {
    let mut trial = Trial::new()?;
    let builder = sccp_trial::founding(trial.endpoints.clone())?
        .with_genesis_post_bootstrap_isi(sccp_trial::funds(50_000));
    let (network, runtime) = sccp_trial::start(builder, "founding_sccp_routes")?;
    runtime.block_on(sccp_trial::check_founding(&network.peer().torii_url()))?;
    let committee = norito::json::to_value(&sccp_trial::committee()?)?;
    trial.facts.insert("committee".into(), committee);
    trial.run(&network, &runtime)
}
