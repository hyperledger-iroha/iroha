//! One stock non-validator endpoint communicating with the independent Makoto observer over the
//! ordinary TLS, authenticated SoraNet and encrypted receive-credit pipeline. No validators run.
#![allow(dead_code)]
#[path = "makoto_peer/bootstrap.rs"]
mod bootstrap;
#[path = "makoto_peer_profile.rs"]
mod profile;
#[path = "makoto_peer/transport.rs"]
mod transport;

use iroha_config::parameters::{actual, user};
use iroha_config_base::read::ConfigReader;
use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair};
use iroha_data_model::{NetworkId, block::decode_framed_signed_block};
use iroha_genesis::GenesisBlock;
use iroha_model_base::peer::Peer;
use iroha_p2p::P2pIdentityKeys;
use iroha_primitives::addr::SocketAddr;
use iroha_sumeragi::message::{
    PayloadManifest, SyncEntry, SyncRequest, SyncResponse, TrafficClass, WireMessage,
};
use std::{fs, io::Write, net::TcpListener, path::Path, time::Duration};
use transport::{Endpoint, Result};

fn keys() -> Result<P2pIdentityKeys> {
    Ok(P2pIdentityKeys::new(
        KeyPair::random_with_algorithm(Algorithm::BlsNormal),
        KeyPair::random_with_algorithm(Algorithm::Ed25519),
    )?)
}
fn root(
    addr: &SocketAddr,
    local: &P2pIdentityKeys,
    remote: &Peer,
    remote_key: &KeyPair,
    genesis: &GenesisBlock,
) -> Result<actual::Root> {
    let mut file = tempfile::NamedTempFile::new()?;
    let node = local.node();
    let tr = local.soranet_transport();
    let signing = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let own_pop = iroha_crypto::bls_normal_pop_prove(node.private_key())?;
    let their_pop = iroha_crypto::bls_normal_pop_prove(remote_key.private_key())?;
    writeln!(
        file,
        r#"chain = "sumeragi-certified-test-chain"
public_key = "{pk}"
private_key = "{sk}"
soranet_transport_public_key = "{tk}"
soranet_transport_private_key = "{ts}"
trusted_peers = ["{remote}"]
trusted_peers_pop = [{{public_key="{pk}",pop_hex="{own}"}},{{public_key="{other}",pop_hex="{their}"}}]
[network]
address = "{addr}"
public_address = "{addr}"
[genesis]
public_key = "{sp}"
expected_hash = "{hash}"
[torii]
address = "{addr}"
[streaming]
identity_public_key = "{sp}"
identity_private_key = "{ss}"
[sumeragi]
role = "observer"
[confidential]
enabled = false
assume_valid = true
"#,
        addr = addr.to_literal(),
        pk = node.public_key(),
        sk = ExposedPrivateKey(node.private_key().clone()),
        tk = tr.public_key(),
        ts = ExposedPrivateKey(tr.private_key().clone()),
        remote = format_args!(
            "{}@{}",
            remote.id().public_key(),
            remote.address().to_literal()
        ),
        own = hex::encode(own_pop),
        their = hex::encode(their_pop),
        other = remote_key.public_key(),
        sp = signing.public_key(),
        ss = ExposedPrivateKey(signing.private_key().clone()),
        hash = NetworkId::from_genesis_hash(genesis.0.hash())
    )?;
    let mut config = ConfigReader::new()
        .without_env()
        .read_toml_with_extends(file.path())
        .map_err(|_| "ephemeral config read")?
        .read_and_complete::<user::Root>()
        .map_err(|_| "ephemeral config fields")?
        .parse()
        .map_err(|_| "ephemeral config validation")?;
    config.network.connect_startup_delay = Duration::from_millis(100);
    config.network.idle_timeout = Duration::from_secs(60);
    config.network.soranet_handshake.pow.difficulty = 1;
    config.network.soranet_handshake.pow.puzzle.memory_kib =
        std::num::NonZeroU32::new(iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB).unwrap();
    config.network.soranet_handshake.pow.puzzle.time_cost = std::num::NonZeroU32::MIN;
    config.network.soranet_handshake.pow.puzzle.lanes = std::num::NonZeroU32::MIN;
    config.network.soranet_handshake.pow.min_ticket_ttl = Duration::from_secs(1);
    Ok(config)
}
#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let genesis = args
        .next()
        .ok_or("GENESIS STOCK VOTES OUTPUT [bad-signature|other-commit]")?;
    let stock = args.next().ok_or("missing stock block directory")?;
    let votes = args.next().ok_or("missing original votes")?;
    let out = args.next().ok_or("missing output directory")?;
    let control = args
        .next()
        .map(|s| s.into_string().map_err(|_| "invalid control"))
        .transpose()?;
    if args.next().is_some()
        || !matches!(
            control.as_deref(),
            None | Some("bad-signature" | "other-commit")
        )
    {
        return Err("unknown control".into());
    }
    let genesis = GenesisBlock(decode_framed_signed_block(&fs::read(genesis)?)?);
    let height_dir = Path::new(&stock);
    let votes = Path::new(&votes);
    let out = Path::new(&out);
    let stock = decode_framed_signed_block(&fs::read(height_dir.join("executed.wire"))?)?;
    let height = stock.header().height().get();
    let archive =
        decode_framed_signed_block(&fs::read(height_dir.join(format!("{height}.wire")))?)?;
    let cut = archive
        .commit_certificate()
        .ok_or("missing certified block")?;
    let entry = SyncEntry {
        manifest: PayloadManifest {
            header: norito::decode_canonical(cut.consensus_header())?,
            availability: norito::decode_canonical(cut.availability())?,
        },
        commit_qc: norito::decode_canonical(cut.commit_qc())?,
    };
    let instance = entry.manifest.header.instance;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr: SocketAddr = listener.local_addr()?.to_string().parse()?;
    let reserved = TcpListener::bind("127.0.0.1:0")?;
    let local_addr: SocketAddr = reserved.local_addr()?.to_string().parse()?;
    let server = keys()?;
    let client = keys()?;
    let server_id = Peer::new(addr.clone(), server.node().public_key().clone());
    let client_id = Peer::new(local_addr.clone(), client.node().public_key().clone());
    let server_cfg = root(&addr, &server, &client_id, client.node(), &genesis)?;
    let client_cfg = root(&local_addr, &client, &server_id, server.node(), &genesis)?;
    let (source, got, server_caps) =
        bootstrap::prepare(&server_cfg, &genesis, client.node().public_key().clone())?;
    let (_, other, remote_caps) =
        bootstrap::prepare(&client_cfg, &genesis, server.node().public_key().clone())?;
    assert_eq!(got, instance);
    assert_eq!(other, instance);
    assert!(
        server_caps
            .consensus
            .as_ref()
            .unwrap()
            .required_host_profiles
            .is_none()
    );
    assert!(
        !server_caps.confidential.as_ref().unwrap().enabled
            && server_caps.confidential.as_ref().unwrap().assume_valid
    );
    fs::create_dir_all(out)?;
    profile::export(
        &client_cfg,
        &server_id,
        remote_caps,
        &out.join("peer.profile"),
        &out.join("observer.key"),
    )?;
    let service = Endpoint::connect(
        server,
        server_cfg.network,
        NetworkId::from_genesis_hash(genesis.0.hash()),
        server_caps,
        source,
        instance,
        Some(listener),
    )
    .await?;
    let mut rx = service.subscribe(TrafficClass::Bulk)?;
    println!("READY");
    std::io::stdout().flush()?;
    service.wait_online().await?;
    println!("AUTHENTICATED");
    std::io::stdout().flush()?;
    let invalid = control.as_deref() == Some("bad-signature");
    let file = if invalid {
        "bad-signature.nrt"
    } else {
        "message.nrt"
    };
    let proposal = fs::read(height_dir.join("fresh-proposal").join(file))?;
    if !invalid {
        for (from, count) in [(height, 0), (height + 1, u16::MAX)] {
            let empty = WireMessage::SyncRequest(SyncRequest {
                instance,
                from_height: from,
                max_count: count,
                max_bytes: 0,
            });
            service.send(empty.encode()?, TrafficClass::Control).await?;
        }
    }
    service.send(proposal, TrafficClass::Proposal).await?;
    if !invalid {
        for _ in 0..2 {
            let received = service
                .receive(&mut rx, |m| matches!(m, WireMessage::SyncResponse(_)))
                .await?;
            assert_eq!(
                received,
                WireMessage::SyncResponse(SyncResponse {
                    instance,
                    blocks: vec![]
                })
                .encode()?
            );
        }
    }
    if let Some(refused) = control {
        if !invalid {
            service
                .send(
                    fs::read(votes.join("other-commit-packet.nrt"))?,
                    TrafficClass::Control,
                )
                .await?;
        }
        let mut peers = service.network.online_peers_receiver();
        tokio::time::timeout(
            Duration::from_secs(15),
            peers.wait_for(|set| set.iter().all(|peer| peer.id() != client_id.id())),
        )
        .await??;
        assert!(rx.try_recv().is_err());
        println!("REFUSED {refused}");
        return Ok(());
    }
    for kind in ["prepare", "commit"] {
        let mut shares = fs::read_dir(votes)?
            .map(|x| x.map(|e| e.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        shares.sort();
        for path in shares {
            let name = path.file_name().unwrap().to_string_lossy();
            if name
                .strip_prefix(&format!("{kind}-"))
                .and_then(|s| s.strip_suffix(".nrt"))
                .is_some_and(|s| s.parse::<u32>().is_ok())
            {
                service.send(fs::read(path)?, TrafficClass::Control).await?;
            }
        }
        service
            .send(
                fs::read(votes.join(format!("{kind}-packet.nrt")))?,
                TrafficClass::Control,
            )
            .await?;
    }
    let request = WireMessage::SyncRequest(SyncRequest {
        instance,
        from_height: height,
        max_count: u16::MAX,
        max_bytes: 0,
    });
    service
        .send(request.encode()?, TrafficClass::Control)
        .await?;
    let received = service
        .receive(&mut rx, |m| matches!(m, WireMessage::SyncResponse(_)))
        .await?;
    let expected = WireMessage::SyncResponse(SyncResponse {
        instance,
        blocks: vec![entry],
    });
    assert_eq!(received, expected.encode()?);
    fs::write(out.join("response.nrt"), received)?;
    println!("CERTIFIED {height}");
    Ok(())
}
