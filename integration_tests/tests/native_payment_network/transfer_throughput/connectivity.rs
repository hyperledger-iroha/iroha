//! Check every validator's live P2P connections before timing or diagnosing paid transfers.

use std::time::Duration;

use eyre::{Result, ensure, eyre};
use integration_tests::http::online_peer_count;
use iroha_test_network::Network;
use tokio::time::{Instant, sleep, timeout_at};

/// Read the online P2P set size from every validator in the same observation round.
pub(super) async fn snapshot<'a>(
    network: &'a Network,
    http: &reqwest::Client,
) -> Vec<(&'a str, Result<u64, String>)> {
    futures_util::future::join_all(network.validators().iter().map(|peer| async move {
        let count = online_peer_count(http, peer)
            .await
            .map_err(|error| error.to_string());
        (peer.mnemonic(), count)
    }))
    .await
}

fn fully_connected(counts: &[(&str, Result<u64, String>)]) -> bool {
    // The fixture contains exactly four permissioned validators and no other P2P endpoints.
    counts.len() == 4 && counts.iter().all(|(_, count)| *count == Ok(3))
}

/// Genesis is installed locally, so applied height one alone does not establish connectivity.
pub(super) async fn wait(network: &Network, http: &reqwest::Client) -> Result<()> {
    let deadline = Instant::now() + network.sync_timeout();
    let mut previous = Vec::new();
    loop {
        let current = timeout_at(deadline, snapshot(network, http))
            .await
            .map_err(|_| eyre!("validator transport readiness timed out: {previous:?}"))?;
        if current != previous {
            eprintln!("validator_transport_readiness={current:?}");
        }
        if fully_connected(&current) {
            return Ok(());
        }
        previous = current;
        ensure!(
            Instant::now() < deadline,
            "validator transport readiness timed out: {previous:?}"
        );
        sleep(Duration::from_millis(250)).await;
    }
}

#[test]
fn readiness_requires_three_remote_connections_on_each_of_four_validators() {
    let mut counts = vec![("a", Ok(3)), ("b", Ok(3)), ("c", Ok(3)), ("d", Ok(3))];
    assert!(fully_connected(&counts));
    assert!(!fully_connected(&counts[..3]));
    for count in [Ok(0), Ok(2), Ok(4), Err("unavailable".to_owned())] {
        counts[2].1 = count;
        assert!(!fully_connected(&counts));
    }
}
