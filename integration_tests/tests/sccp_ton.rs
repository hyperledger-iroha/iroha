//! Taira XOR and KUSD to TON on four validators.
//!
//! The test founds a network with the private-payments recipe of the SCCP foundation and a test-network
//! operator (`specs/sccp.md` §4.14.8), writes everything a participant knows about it to
//! `SCCP_TON_DIR` and keeps it running until the file `stop` appears there. Scripts then act as
//! the operator and as a user, with the released commands and over the HTTP interface of the
//! validators. The light client of Taira follows the public TON testnet, which is only read, or
//! the liteserver in `SCCP_TON_LITESERVER` (`<ip>:<port>:<base64 key>`). It runs on request:
//!
//! ```text
//! cargo build -p irohad -p iroha_cli --bins
//! SCCP_TON_DIR=<directory> cargo test -p integration_tests --test sccp_ton -- --ignored --nocapture
//! ```

#[allow(dead_code, reason = "this trial starts its script outside of the test")]
mod sccp_trial;

use std::time::{Duration, Instant};

use eyre::{Result, ensure, eyre};
use integration_tests::sandbox;
use iroha_test_network::init_instruction_registry;

/// How long the network waits for `stop`.
const LIFETIME: Duration = Duration::from_secs(4 * 60 * 60);

#[test]
#[ignore = "runs until a script has finished with the network"]
fn taira_network_for_the_ton_bridge() -> Result<()> {
    init_instruction_registry();
    let directory = sccp_trial::directory("SCCP_TON_DIR", "sccp-ton")?;
    let stop = directory.join("stop");
    for stale in [&stop, &directory.join("network.json")] {
        if stale.exists() {
            std::fs::remove_file(stale)?;
        }
    }
    let endpoints: sccp_trial::Endpoints = std::env::var("SCCP_TON_LITESERVER")
        .map(|liteserver| ("ton_testnet_liteservers", vec![liteserver]))
        .into_iter()
        .collect();
    let builder = sccp_trial::builder(endpoints.clone())?
        .with_genesis_post_bootstrap_isi(sccp_trial::funds(10_000));
    let (network, runtime) = sandbox::start_network_blocking_or_skip(builder, "taira_ton")?
        .ok_or_else(|| eyre!("this test needs four validator processes"))?;
    runtime.block_on(network.ensure_blocks(1))?;
    runtime.block_on(sccp_trial::check_founding(&network.peer().torii_url()))?;
    sccp_trial::export(&directory, &network, &endpoints, sccp_trial::kusd())?;
    println!("network ready in {}", directory.display());
    let started = Instant::now();
    while !stop.exists() {
        ensure!(started.elapsed() < LIFETIME, "nobody wrote `stop`");
        std::thread::sleep(Duration::from_secs(1));
    }
    drop(network);
    Ok(())
}
