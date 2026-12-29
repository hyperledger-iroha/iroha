fn inspect_private_network(network: &Network) -> Result<()> {
    ensure!(
        network.chain_id().as_str() == METER_CHAIN,
        "wrong private chain"
    );
    ensure!(
        network.peers().len() == 4 && network.all_peers().count() == 4,
        "expected exactly four validators"
    );
    let mut ports = std::collections::BTreeSet::new();
    for peer in network.peers() {
        ensure!(peer.latest_start_config().is_none(), "peer already started");
        for endpoint in [peer.p2p_address(), peer.api_address()] {
            let addr: std::net::SocketAddr = endpoint.to_string().parse()?;
            ensure!(
                addr.ip().is_loopback() && addr.port() != 0 && ports.insert(addr.port()),
                "expected distinct loopback endpoints"
            );
        }
    }

    // This method checks the retained signed block against the generated
    // manifest and the original signer before returning its exact identity.
    let original = network.native_genesis_provisioning_bundle()?;
    let id = network.network_id();
    ensure!(
        id.as_genesis_hash() == &original.block_hash
            && original.block_hash == network.genesis().0.hash(),
        "inconsistent signed genesis"
    );
    Ok(())
}

// Use a dedicated local chain for these four test validators.
const METER_CHAIN: &str = "00000000-0000-0000-0000-000000122728";
