//! Taira XOR to Solana and back, on four validators and a local Solana cluster
//! (`specs/sccp_solana.md` §7).
//!
//! The test founds a network with the private-payments recipe of the SCCP foundation and a test-network
//! operator (§4.14.8) and hands it to `contracts/solana/sccp/tests/end_to_end.mjs`, which drives
//! the released commands as an operator and a user would. Taira's validator generation changes
//! once on the way, after a real hour, so the test takes about 80 minutes. It needs Node, the
//! Agave binaries, the built program and the `iroha` binary, so it runs only on request:
//!
//! ```text
//! contracts/solana/sccp/scripts/build.sh
//! cargo build -p irohad -p iroha_cli --bins
//! SCCP_NODE_ROOT=<package.json with @solana/web3.js> \
//!   cargo test -p integration_tests --test sccp_solana -- --ignored --nocapture
//! ```

mod sccp_trial;

use eyre::{Result, eyre};
use integration_tests::sandbox;
use iroha_test_network::init_instruction_registry;

#[test]
#[ignore = "needs Node, the Agave binaries and the built Solana program"]
fn xor_moves_to_solana_and_back() -> Result<()> {
    init_instruction_registry();
    let directory = sccp_trial::directory("SCCP_SOLANA_DIR", "sccp-solana")?;
    // The keepers need the address of the cluster before it exists.
    let solana_rpc = sccp_trial::future_server()?;
    let endpoints = vec![("solana_testnet", vec![solana_rpc.clone()])];
    let builder = sccp_trial::builder(endpoints.clone())?;
    let (network, runtime) =
        sandbox::start_network_blocking_or_skip(builder, "xor_moves_to_solana")?
            .ok_or_else(|| eyre!("this test needs four validator processes"))?;
    runtime.block_on(network.ensure_blocks(1))?;
    runtime.block_on(sccp_trial::check_founding(&network.peer().torii_url()))?;
    let restarts = sccp_trial::serve_restarts(&network, runtime.handle().clone())?;
    sccp_trial::run(
        &directory,
        &network,
        &endpoints,
        [
            ("solana_rpc".into(), solana_rpc.into()),
            ("restart".into(), restarts.into()),
        ]
        .into(),
        "contracts/solana/sccp/tests/end_to_end.mjs",
    )
}
