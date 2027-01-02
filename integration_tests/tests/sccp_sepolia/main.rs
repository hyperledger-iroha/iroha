//! Taira XOR to Ethereum Sepolia and back, on four validators and a local EVM with Sepolia's chain
//! id (`specs/sccp.md` §11).
//!
//! Each test founds a network with the private-payments recipe of the SCCP foundation and a
//! test-network operator (§4.14.8) and hands it to `contracts/evm/sccp/test/sccp_sepolia_trial.js`, which drives
//! the released commands as an operator, a relayer and a user would, against the contract of this
//! checkout. Taira's validator generation changes once on the way, after a real hour, so each test
//! takes about 80 minutes.
//!
//! - `xor_reaches_the_sepolia_contract` runs Taira's light client on the real Sepolia, over public
//!   endpoints and read-only. The contract is not deployed there, so Taira cannot confirm what
//!   happens on the local EVM: the test covers the way from Taira to Ethereum.
//! - `xor_moves_to_a_local_sepolia_and_back` puts a stand-in for Sepolia's beacon chain on top of
//!   the local EVM, so Taira proves every transaction on it, and covers both ways.
//!
//! They need Node, the packages of `scripts/contract_tooling/evm-runtime` and the binaries, so they
//! run only on request:
//!
//! ```text
//! (cd scripts/contract_tooling/evm-runtime && npm ci --ignore-scripts)
//! cargo build -p irohad -p iroha_cli --bins
//! cargo test -p integration_tests --test sccp_sepolia -- --ignored --nocapture --test-threads=1
//! ```

mod beacon;
#[path = "../sccp_trial/mod.rs"]
mod sccp_trial;

use eyre::{Result, eyre};
use integration_tests::sandbox;
use iroha_test_network::init_instruction_registry;

/// Public endpoints of Sepolia. The two beacon nodes run different software for different owners.
const BEACON: [&str; 2] = [
    "https://ethereum-sepolia-beacon-api.publicnode.com",
    "https://lodestar-sepolia.chainsafe.io",
];
const EXECUTION: [&str; 2] = [
    "https://ethereum-sepolia-rpc.publicnode.com",
    "https://sepolia.gateway.tenderly.co",
];

/// Found a network whose light client reads `beacon` and `execution`, and run the trial against
/// the contract's chain, which the script serves at `evm`.
fn trial(name: &str, evm: String, beacon: Vec<String>, execution: Vec<String>) -> Result<()> {
    init_instruction_registry();
    let directory = sccp_trial::directory("SCCP_SEPOLIA_DIR", "sccp-sepolia")?.join(name);
    std::fs::create_dir_all(&directory)?;
    let confirmed = execution.contains(&evm);
    let endpoints = vec![
        ("ethereum_sepolia_beacon", beacon),
        ("ethereum_sepolia_execution", execution),
    ];
    let builder = sccp_trial::builder(endpoints.clone())?;
    let (network, runtime) = sandbox::start_network_blocking_or_skip(builder, name)?
        .ok_or_else(|| eyre!("this test needs four validator processes"))?;
    runtime.block_on(network.ensure_blocks(1))?;
    runtime.block_on(sccp_trial::check_founding(&network.peer().torii_url()))?;
    sccp_trial::run(
        &directory,
        &network,
        &endpoints,
        [
            ("evm".into(), evm.into()),
            ("confirmed".into(), confirmed.into()),
        ]
        .into(),
        "contracts/evm/sccp/test/sccp_sepolia_trial.js",
    )
}

#[test]
#[ignore = "reads the public Sepolia and takes about 80 minutes"]
fn xor_reaches_the_sepolia_contract() -> Result<()> {
    trial(
        "live",
        sccp_trial::future_server()?,
        BEACON.map(Into::into).into(),
        EXECUTION.map(Into::into).into(),
    )
}

#[test]
#[ignore = "takes about 80 minutes"]
fn xor_moves_to_a_local_sepolia_and_back() -> Result<()> {
    let evm = sccp_trial::future_server()?;
    let beacon = beacon::serve_beacon(&evm)?;
    trial("local", evm.clone(), vec![beacon], vec![evm])
}
