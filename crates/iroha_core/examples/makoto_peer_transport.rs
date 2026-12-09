//! Connect the Makoto nonvoting reader to one configured authenticated Iroha service peer.
//! The local pipe carries length-delimited canonical Sumeragi wire messages.
#[path = "makoto_peer/transport.rs"]
mod transport;

#[path = "makoto_peer/bootstrap.rs"]
mod bootstrap;
use bootstrap::{load, read_genesis};
use iroha_config::parameters::actual;
use iroha_crypto::PublicKey;
use iroha_data_model::NetworkId;
use iroha_genesis::GenesisBlock;
use iroha_p2p::P2pIdentityKeys;
use std::path::Path;
use transport::{Endpoint, Result};

async fn run(config: actual::Root, genesis: GenesisBlock, remote: PublicKey) -> Result<()> {
    let (source, instance, caps) = bootstrap::prepare(&config, &genesis, remote)?;
    let network_id = NetworkId::from_genesis_hash(config.genesis.expected_hash);
    let keys = P2pIdentityKeys::new(
        config.common.key_pair,
        config.common.soranet_transport_key_pair,
    )?;
    let endpoint = Endpoint::connect(
        keys,
        config.network,
        network_id,
        caps,
        source,
        instance,
        None,
    )
    .await?;
    transport::bridge(endpoint).await
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [config, genesis, source]: [String; 3] = args.try_into().map_err(
        |_| "usage: makoto_peer_transport OBSERVER.toml GENESIS.wire REMOTE_BLS_PUBLIC_KEY",
    )?;
    let config = load(Path::new(&config))?;
    let genesis = read_genesis(Path::new(&genesis), &config.genesis)?;
    run(config, genesis, source.parse()?).await
}
