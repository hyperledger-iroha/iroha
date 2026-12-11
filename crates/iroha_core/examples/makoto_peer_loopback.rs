//! Replay the public Rust history through two authenticated, loopback-only SoraNet peers.
//! The ordinary observer stdin/stdout interface is identical to makoto_peer_transport.
#[path = "makoto_peer/transport.rs"]
mod transport;

use iroha_config::parameters::{actual::Network, user};
use iroha_config_base::{WithOrigin, read::ConfigReader};
use iroha_core::sumeragi::node;
use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair};
use iroha_data_model::{
    NetworkId,
    block::{SignedBlock, decode_framed_signed_block},
};
use iroha_model_base::peer::Peer;
use iroha_p2p::{P2pIdentityKeys, network::HandshakeCapabilities};
use iroha_primitives::addr::SocketAddr;
use iroha_sumeragi::{
    message::{PayloadRequest, SyncRequest, SyncResponse, TrafficClass, WireMessage},
    types::Hash32,
};
use std::{
    collections::BTreeMap, io::Write, net::TcpListener, num::NonZeroU32, path::Path, time::Duration,
};
use transport::{Endpoint, Result};
const HISTORY: [&[u8]; 3] = [
    include_bytes!("../../../fixtures/core/first_release_history/block-1.wire"),
    include_bytes!("../../../fixtures/core/first_release_history/block-2.wire"),
    include_bytes!("../../../fixtures/core/first_release_history/block-3.wire"),
];

#[path = "makoto_peer/original_rows.rs"]
mod original_rows;
use original_rows::{Block, captured};
fn capture() -> Result<(SignedBlock, BTreeMap<u64, Block>)> {
    let genesis = decode_framed_signed_block(HISTORY[0])?;
    let mut blocks = BTreeMap::new();
    for wire in &HISTORY[1..] {
        let b = captured(&decode_framed_signed_block(wire)?)?;
        blocks.insert(b.entry.commit_qc.height, b);
    }
    Ok((genesis, blocks))
}

fn new_keys() -> Result<P2pIdentityKeys> {
    Ok(P2pIdentityKeys::new(
        KeyPair::random_with_algorithm(Algorithm::BlsNormal),
        KeyPair::random_with_algorithm(Algorithm::Ed25519),
    )?)
}

fn socket() -> Result<(TcpListener, SocketAddr)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?.to_string().parse()?;
    Ok((listener, addr))
}

fn config(
    dir: &Path,
    addr: &SocketAddr,
    keys: &P2pIdentityKeys,
    genesis: &SignedBlock,
) -> Result<Network> {
    // Only the P2P projection is retained. All identities here are ephemeral, independent
    // of the four capture signers. The temporary TOML file is created owner-private.
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    let identity = keys.node();
    let transport = keys.soranet_transport();
    let streaming = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let pop = iroha_crypto::bls_normal_pop_prove(identity.private_key())?;
    writeln!(
        file,
        r#"chain = "sumeragi-node-test"
public_key = "{node_pk}"
private_key = "{node_sk}"
soranet_transport_public_key = "{transport_pk}"
soranet_transport_private_key = "{transport_sk}"
trusted_peers_pop = [{{public_key = "{node_pk}", pop_hex = "{pop}"}}]
[network]
address = "{addr}"
public_address = "{addr}"
[genesis]
public_key = "{stream_pk}"
expected_hash = "{expected}"
[torii]
address = "{addr}"
[streaming]
identity_public_key = "{stream_pk}"
identity_private_key = "{stream_sk}"
"#,
        node_pk = identity.public_key(),
        node_sk = ExposedPrivateKey(identity.private_key().clone()),
        transport_pk = transport.public_key(),
        transport_sk = ExposedPrivateKey(transport.private_key().clone()),
        stream_pk = streaming.public_key(),
        stream_sk = ExposedPrivateKey(streaming.private_key().clone()),
        pop = hex::encode(pop),
        expected = NetworkId::from_genesis_hash(genesis.hash()),
        addr = addr.to_literal()
    )?;
    let mut cfg = ConfigReader::new()
        .without_env()
        .read_toml_with_extends(file.path())
        .map_err(|_| "read ephemeral config")?
        .read_and_complete::<user::Root>()
        .map_err(|_| "ephemeral config fields")?
        .parse()
        .map_err(|_| "ephemeral config validation")?
        .network;
    cfg.address = WithOrigin::inline(addr.clone());
    cfg.public_address = WithOrigin::inline(addr.clone());
    cfg.connect_startup_delay = Duration::ZERO;
    cfg.idle_timeout = Duration::from_secs(45);
    // The ordinary handshake still solves and verifies its puzzle under the same chosen policy.
    cfg.soranet_handshake.pow.difficulty = 1;
    cfg.soranet_handshake.pow.puzzle.memory_kib =
        NonZeroU32::new(iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB).unwrap();
    cfg.soranet_handshake.pow.puzzle.time_cost = NonZeroU32::MIN;
    cfg.soranet_handshake.pow.puzzle.lanes = NonZeroU32::MIN;
    cfg.soranet_handshake.pow.revocation_store_path = dir
        .join(format!("revocations-{}", addr.port()))
        .display()
        .to_string()
        .into();
    Ok(cfg)
}

async fn serve(endpoint: Endpoint, blocks: BTreeMap<u64, Block>, instance: Hash32) -> Result<()> {
    let mut requests = endpoint.subscribe(TrafficClass::Control)?;
    endpoint.wait_online().await?;
    loop {
        let bytes = endpoint
            .receive(&mut requests, |m| {
                matches!(
                    m,
                    WireMessage::SyncRequest(_) | WireMessage::PayloadRequest(_)
                )
            })
            .await?;
        match WireMessage::decode(&bytes, 1024)? {
            WireMessage::SyncRequest(r) => {
                // One complete entry at a time, including Rust's single-entry byte-budget exception.
                let entries = blocks
                    .get(&r.from_height)
                    .map(|b| b.entry.clone())
                    .into_iter()
                    .collect();
                let response = WireMessage::SyncResponse(SyncResponse {
                    instance,
                    blocks: entries,
                });
                endpoint
                    .send(response.encode()?, TrafficClass::Bulk)
                    .await?;
            }
            WireMessage::PayloadRequest(r) => {
                if let Some(block) = blocks
                    .get(&r.height)
                    .filter(|b| b.entry.commit_qc.block_hash == r.block_hash)
                {
                    let manifest = WireMessage::PayloadManifest(block.entry.manifest.clone());
                    endpoint
                        .send(manifest.encode()?, manifest.traffic_class())
                        .await?;
                    for chunk in &block.rows {
                        let m = WireMessage::PayloadChunk(chunk.clone());
                        endpoint.send(m.encode()?, m.traffic_class()).await?;
                    }
                }
            }
            _ => return Err("unexpected request".into()),
        }
    }
}

fn emit(dir: &Path, blocks: &BTreeMap<u64, Block>, instance: Hash32) -> Result<()> {
    std::fs::create_dir(dir)?;
    let mut input = Vec::new();
    let mut output = Vec::new();
    for (height, b) in blocks {
        let sync = WireMessage::SyncRequest(SyncRequest {
            instance,
            from_height: *height,
            max_count: 1,
            max_bytes: 65_535,
        });
        transport::write_record(&mut input, &sync.encode()?)?;
        let reply = WireMessage::SyncResponse(SyncResponse {
            instance,
            blocks: vec![b.entry.clone()],
        });
        transport::write_record(&mut output, &reply.encode()?)?;
        let request = WireMessage::PayloadRequest(PayloadRequest {
            instance,
            height: *height,
            block_hash: b.entry.commit_qc.block_hash,
        });
        transport::write_record(&mut input, &request.encode()?)?;
        for row in &b.rows {
            transport::write_record(
                &mut output,
                &WireMessage::PayloadChunk(row.clone()).encode()?,
            )?;
        }
    }
    std::fs::write(dir.join("requests.bin"), input)?;
    std::fs::write(dir.join("responses.bin"), output)?;
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() -> Result<()> {
    let (genesis, blocks) = capture()?;
    let instance = node::root_instance(&genesis, "sumeragi-node-test")?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag, path] if flag == "--export" => return emit(Path::new(path), &blocks, instance),
        [] => (),
        _ => return Err("usage: makoto_peer_loopback [--export NEW_DIR]".into()),
    }
    let network = NetworkId::from_genesis_hash(genesis.hash());
    let dir = tempfile::tempdir()?;
    let server = new_keys()?;
    let observer = new_keys()?;
    let (sl, sa) = socket()?;
    let (ol, oa) = socket()?;
    let server_peer = Peer::new(sa.clone(), server.node().public_key().clone());
    let observer_peer = Peer::new(oa.clone(), observer.node().public_key().clone());
    let sc = config(dir.path(), &sa, &server, &genesis)?;
    let oc = config(dir.path(), &oa, &observer, &genesis)?;
    let caps = || HandshakeCapabilities {
        consensus: None,
        confidential: None,
        crypto: None,
    };
    let server = Endpoint::connect(
        server,
        sc,
        network,
        caps(),
        observer_peer,
        instance,
        Some(sl),
    )
    .await?;
    let observer = Endpoint::connect(
        observer,
        oc,
        network,
        caps(),
        server_peer,
        instance,
        Some(ol),
    )
    .await?;
    tokio::select! {
        result=serve(server,blocks,instance)=>result,
        result=transport::bridge(observer)=>result,
    }
}
