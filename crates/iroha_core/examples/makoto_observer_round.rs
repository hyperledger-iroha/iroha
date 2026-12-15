//! One stock non-validator endpoint communicating with the independent Makoto observer over the
//! ordinary TLS, authenticated SoraNet and encrypted receive-credit pipeline. No validators run.
#![allow(dead_code)]
#[path = "makoto_peer/bootstrap.rs"]
mod bootstrap;
#[path = "makoto_peer/original_rows.rs"]
mod original_rows;
#[path = "makoto_peer_profile.rs"]
mod profile;
#[path = "makoto_peer/transport.rs"]
mod transport;

use iroha_allocation::AllocationBudget;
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

fn acquisition(
    directory: &Path,
    entry: &SyncEntry,
) -> Result<(
    iroha_sumeragi::availability::PayloadAcquisition,
    iroha_core::sumeragi::crypto::BlsCrypto,
)> {
    use iroha_sumeragi::availability::{AvailabilitySource, PayloadAcquisition};
    let header = &entry.manifest.header;
    let schedule: iroha_data_model::sumeragi_finality::ConsensusSchedule =
        norito::codec::decode_adaptive(&fs::read(directory.join("consensus-schedule.bare"))?)?;
    let slot = schedule
        .ready(header.height)
        .map_err(|_| "missing stock height")?;
    let crypto = iroha_core::sumeragi::crypto::BlsCrypto::new();
    for member in &slot.epoch.committee {
        crypto.admit(member.validator.public_key(), &member.proof_of_possession)?;
    }
    let source = AvailabilitySource::new(
        header.instance,
        header.height,
        entry.commit_qc.block_hash,
        slot.height_config().map_err(|_| "invalid stock height")?,
    )
    .map_err(|_| "unbound stock availability source")?;
    Ok((
        PayloadAcquisition::new(source, entry.manifest.clone()),
        crypto,
    ))
}

fn certified_entry(archive: &iroha_data_model::block::SignedBlock) -> Result<SyncEntry> {
    let cut = archive
        .commit_certificate()
        .ok_or("missing certified block")?;
    Ok(SyncEntry {
        manifest: PayloadManifest {
            header: norito::decode_canonical(cut.consensus_header())?,
            availability: norito::decode_canonical(cut.availability())?,
        },
        commit_qc: norito::decode_canonical(cut.commit_qc())?,
    })
}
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
    let genesis = args.next().ok_or("GENESIS STOCK VOTES OUTPUT [MODE]")?;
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
            None | Some(
                "bad-signature"
                    | "other-commit"
                    | "rows"
                    | "bad-row"
                    | "chain"
                    | "chain-unsolicited"
            )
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
    let entry = certified_entry(&archive)?;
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
    let rounds = if matches!(control.as_deref(), Some("chain" | "chain-unsolicited")) {
        2
    } else {
        1
    };
    let mut ctrl = service.subscribe(TrafficClass::Control)?;
    for i in 0..rounds {
        let (stock_dir, vote_dir, result_dir) = if i == 0 {
            (height_dir.to_owned(), votes.to_owned(), out.to_owned())
        } else {
            let result = out.join("successor");
            fs::create_dir_all(&result)?;
            (
                height_dir.join("fresh-height-3"),
                votes.join("successor"),
                result,
            )
        };
        let height_dir = stock_dir.as_path();
        let votes = vote_dir.as_path();
        let out = result_dir.as_path();
        let at_height = height + i;
        let archive =
            decode_framed_signed_block(&fs::read(height_dir.join(format!("{at_height}.wire")))?)?;
        let entry = certified_entry(&archive)?;
        let height = at_height;
        let control = control.as_deref();
        let invalid = control == Some("bad-signature");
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
        if control != Some("chain-unsolicited") || height == 2 {
            service.send(proposal, TrafficClass::Proposal).await?;
        }
        if let Some(mode @ ("rows" | "bad-row" | "chain" | "chain-unsolicited")) = control {
            let request = service
                .receive(&mut ctrl, |m| matches!(m, WireMessage::PayloadRequest(_)))
                .await?;
            let expected = WireMessage::PayloadRequest(iroha_sumeragi::message::PayloadRequest {
                instance,
                height,
                block_hash: entry.commit_qc.block_hash,
            });
            assert_eq!(request, expected.encode()?);
            let announced = WireMessage::PayloadManifest(entry.manifest.clone());
            service
                .send(announced.encode()?, announced.traffic_class())
                .await?;
            let mut rows = original_rows::captured(&archive)?.rows;
            let (mut job, verifier) = acquisition(height_dir, &entry)?;
            let budget = AllocationBudget::new(128 << 20);
            if mode == "chain-unsolicited" {
                // Withhold systematic rows and supply exactly k original rows per stripe.
                let layout = iroha_sumeragi::availability::recommended_data_availability_layout();
                let n = u32::from(layout.data_shards) + u32::from(layout.parity_shards);
                rows.retain(|row| row.index % n >= u32::from(layout.parity_shards));
            }
            rows.reverse();
            if mode == "bad-row" {
                let mut damaged = rows[0].bytes.as_slice().to_vec();
                damaged[0] ^= 1;
                rows[0].bytes = iroha_sumeragi::availability::RowBytes::from_untrusted(damaged)?;
                assert!(matches!(
                    job.push(rows[0].clone(), &budget, &verifier),
                    Err((_, iroha_sumeragi::availability::AcquisitionError::Row(_)))
                ));
                service
                    .send(
                        WireMessage::PayloadChunk(rows.remove(0)).encode()?,
                        TrafficClass::Bulk,
                    )
                    .await?;
            } else {
                for (i, row) in rows.into_iter().enumerate() {
                    assert!(
                        job.push(row.clone(), &budget, &verifier)
                            .map_err(|_| "stock rejected an original")?
                    );
                    let frame = WireMessage::PayloadChunk(row.clone()).encode()?;
                    service.send(frame.clone(), TrafficClass::Bulk).await?;
                    if i == 0 {
                        assert!(
                            !job.push(row, &budget, &verifier)
                                .map_err(|_| "stock rejected a duplicate")?
                        );
                        service.send(frame, TrafficClass::Bulk).await?;
                    }
                }
                let stock_body = job
                    .complete(&budget, &verifier)
                    .map_err(|_| "stock recovery failed")?;
                assert_eq!(
                    stock_body.payload().as_slice(),
                    fs::read(height_dir.join("block.nrt"))?
                );
            }
        }
        if !invalid && control != Some("bad-row") {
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
        if let Some(refused @ ("bad-row" | "other-commit" | "bad-signature")) = control {
            if refused == "other-commit" {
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
            if kind == "prepare" && height == 2 && control == Some("chain-unsolicited") {
                let upcoming = height_dir.join("fresh-height-3/fresh-proposal/message.nrt");
                service
                    .send(fs::read(upcoming)?, TrafficClass::Proposal)
                    .await?;
            }
        }
        if control == Some("chain-unsolicited") && height == 2 {
            continue;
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
    }
    Ok(())
}

#[test]
fn observer_bootstrap_advertises_the_signed_execution_policy() -> Result<()> {
    use iroha_data_model::{
        block::consensus::SumeragiGenesisContextParameters,
        isi::{InstructionBox, SetParameter},
        parameter::{Parameter, system::SumeragiParameters},
        sumeragi_finality::test_fixtures::NativeFinalityFixture,
    };

    iroha_genesis::init_instruction_registry();
    let fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    let mut extra: Vec<InstructionBox> =
        vec![SetParameter::new(Parameter::Custom(fees.into_custom_parameter().unwrap())).into()];
    extra.extend(
        SumeragiParameters::default().parameters().map(|parameter| {
            InstructionBox::from(SetParameter::new(Parameter::Sumeragi(parameter)))
        }),
    );
    let fixture = NativeFinalityFixture::start_with_genesis_extension(
        "sumeragi-certified-test-chain",
        SumeragiGenesisContextParameters::recommended().nexus_amx_context_hash,
        extra,
    );
    let genesis = GenesisBlock(fixture.genesis().clone());
    let local = keys()?;
    let remote = keys()?;
    let peer = Peer::new(
        "127.0.0.1:12001".parse()?,
        remote.node().public_key().clone(),
    );
    let config = root(
        &"127.0.0.1:12002".parse()?,
        &local,
        &peer,
        remote.node(),
        &genesis,
    )?;
    let (_, instance, caps) =
        bootstrap::prepare(&config, &genesis, remote.node().public_key().clone())?;
    let caps = caps.consensus.expect("observer consensus handshake");
    let signed =
        iroha_genesis::signed_genesis_consensus_metadata(&genesis.0).expect("signed metadata");
    assert_eq!(caps.consensus_fingerprint, instance.0);
    assert_eq!(
        caps.config.execution_policy_hash, signed.sumeragi_context.execution_policy_hash,
        "observer must advertise the signed execution policy"
    );
    Ok(())
}
