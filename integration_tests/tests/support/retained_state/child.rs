//! Reconstruct the governed child ledger from a stopped validator's own retained prefix.

use std::{collections::BTreeSet, sync::Arc};

use eyre::{Result, ensure, eyre};
use iroha_core::state::State;
use iroha_test_network::{Network, NetworkPeer};

#[path = "../retained_state.rs"]
#[expect(
    dead_code,
    reason = "the child uses its own height bound and recorded launch profile"
)]
mod strict;

// The five separately approved upgrades each require twelve heights. Include
// the prior work, contract deployment, two-transfer source and redemption checks.
fn check_child_tip(height: u64) -> Result<()> {
    ensure!(
        (2..=85).contains(&height),
        "unexpected governed child replay height {height}"
    );
    Ok(())
}

/// Authenticate the exact height observed on all four peers before stopping this validator.
pub(super) fn replay(
    network: &Network,
    peer: &NetworkPeer,
    expected_height: u64,
) -> Result<Arc<State>> {
    check_child_tip(expected_height)?;
    let validators = network.validators();
    ensure!(
        !peer.is_running() && validators.iter().any(|member| std::ptr::eq(member, peer)),
        "child replay requires a stopped validator of this network"
    );
    let voters = validators
        .iter()
        .map(NetworkPeer::id)
        .collect::<BTreeSet<_>>();
    ensure!(validators.len() == 4 && voters.len() == 4);
    let (path, sora) = peer
        .latest_start_config()
        .ok_or_else(|| eyre!("missing child validator run configuration"))?;
    let chain = network.chain_id();
    let config = strict::read_replay_config(&path, &peer.kura_store_dir(), &chain, sora)?;
    let inputs =
        strict::prepare_replay(config, &network.genesis(), &chain, &voters, expected_height)?;
    let state = strict::replay_exact(inputs, expected_height)?;
    ensure!(*state.network_id_ref() == network.network_id());
    Ok(state)
}

#[test]
fn child_replay_requires_a_bounded_post_genesis_tip() {
    for height in [0, 1, 86, u64::MAX] {
        assert!(check_child_tip(height).is_err());
    }
    for height in [2, 70, 85] {
        assert!(check_child_tip(height).is_ok());
    }
}
