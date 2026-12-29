//! The private network of the four seats.
//!
//! It is the node's own peer network with everything else turned off: no address gossip, no
//! relay, no proxy, no QUIC, and no peer but the three other validators of the signed choices.
//! Every connection is authenticated with the validator keys, as between nodes. This program
//! opens no public interface, runs no lane agent and sends no transactions to other seats.

use super::{
    Path, Result, network_id,
    seat::{Seat, others},
};
use iroha_config::parameters::actual::RelayMode;
use iroha_config_base::WithOrigin;
use iroha_core::IrohaNetwork;
use iroha_crypto::PublicKey;
use iroha_futures::supervisor::{Child, ShutdownSignal};
use iroha_model_base::peer::PeerId;
use iroha_p2p::{
    P2pIdentityKeys,
    network::{
        HandshakeCapabilities,
        message::{UpdatePeers, UpdateTopology},
    },
};
use std::{net::SocketAddr, time::Duration};
use tokio::runtime::{Builder, Runtime};

const WORKERS: usize = 2;

/// The running network. Dropping it closes every connection.
pub(super) struct Mesh {
    pub(super) network: IrohaNetwork,
    shutdown: ShutdownSignal,
    _child: Child,
    _runtime: Runtime,
}

impl Drop for Mesh {
    fn drop(&mut self) {
        self.shutdown.send();
    }
}

/// Four different addresses that no other network can reach.
///
/// Loopback and private ranges only. The message never repeats an address.
pub(super) fn private_addresses(addresses: [&str; 4]) -> Result<[SocketAddr; 4]> {
    let mut parsed = Vec::with_capacity(4);
    for (index, text) in addresses.iter().enumerate() {
        let address: SocketAddr = text
            .parse()
            .map_err(|_| format!("ADDRESS_{} is not IP:PORT", index + 1))?;
        let private = match address.ip() {
            std::net::IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
            std::net::IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
        };
        if !private || address.port() == 0 {
            return Err(format!(
                "ADDRESS_{} is not a loopback or private address with a port",
                index + 1
            )
            .into());
        }
        if parsed.contains(&address) {
            return Err(format!("ADDRESS_{} is used twice", index + 1).into());
        }
        parsed.push(address);
    }
    parsed
        .try_into()
        .map_err(|_| "expected four addresses".into())
}

impl Mesh {
    /// Listen on this seat's own address and connect to the three others.
    pub(super) fn start(
        seat: &Seat,
        network: [u8; 32],
        committee: &[PublicKey; 4],
        addresses: &[SocketAddr; 4],
        run: &Path,
    ) -> Result<Self> {
        let peers: Vec<(PeerId, SocketAddr)> = others(committee, seat.position)
            .map(|(position, key)| (PeerId::new(key.clone()), addresses[position]))
            .collect();
        let own = addresses[seat.position];
        let mut config = seat.config.network.clone();
        config.address = WithOrigin::inline(own.into());
        config.public_address = WithOrigin::inline(own.into());
        config.connect_startup_delay = Duration::ZERO;
        config.relay_mode = RelayMode::Disabled;
        config.relay_hub_addresses.clear();
        config.trust_gossip = false;
        config.p2p_proxy = None;
        config.p2p_proxy_required = false;
        config.p2p_no_proxy.clear();
        config.p2p_proxy_tls_pinned_cert_der_base64 = None;
        config.quic_enabled = false;
        config.quic_datagrams_enabled = false;
        config.allowlist_only = true;
        config.allow_keys = peers
            .iter()
            .map(|(peer, _)| peer.public_key().clone())
            .collect();
        config.deny_keys.clear();
        // The node's own address rules are for the public network.
        config.allow_cidrs.clear();
        config.deny_cidrs.clear();
        config.outbound_dial_allow_cidrs.clear();
        config.outbound_dial_deny_cidrs.clear();
        config.outbound_dial_allow_dns_suffixes.clear();
        config.outbound_dial_deny_dns_suffixes.clear();
        // The live node owns the configured file.
        config.soranet_handshake.pow.revocation_store_path = run
            .join("ticket-revocations.norito")
            .to_str()
            .ok_or("RUN is no plain text path")?
            .to_owned()
            .into();
        let common = &seat.config.common;
        let keys = P2pIdentityKeys::new(
            common.key_pair.clone(),
            common.soranet_transport_key_pair.clone(),
        )
        .map_err(|_| "SEAT_CONFIG has no usable transport key")?;
        let runtime = Builder::new_multi_thread()
            .worker_threads(WORKERS)
            .enable_all()
            .build()?;
        let shutdown = ShutdownSignal::new();
        let (handle, child) = runtime
            .block_on(IrohaNetwork::start_with_crypto_and_initial_authorities(
                keys,
                config,
                network_id(network),
                HandshakeCapabilities {
                    consensus: None,
                    confidential: None,
                    crypto: None,
                },
                peers.iter().map(|(peer, _)| peer.clone()).collect(),
                peers.iter().map(|(peer, _)| peer.clone()).collect(),
                None,
                shutdown.clone(),
            ))
            .map_err(|error| format!("cannot start the private network: {error}"))?;
        handle.update_topology(UpdateTopology(
            peers.iter().map(|(peer, _)| peer.clone()).collect(),
        ));
        handle.update_peers_addresses(UpdatePeers(
            peers
                .into_iter()
                .map(|(peer, address)| (peer, address.into()))
                .collect(),
        ));
        Ok(Self {
            network: handle,
            shutdown,
            _child: child,
            _runtime: runtime,
        })
    }

    /// How many of the four seats are connected, with this one.
    pub(super) fn connected(&self, committee: &[PublicKey; 4], own: usize) -> usize {
        1 + self.network.online_peers(|online| {
            others(committee, own)
                .filter(|(_, key)| online.iter().any(|peer| peer.id().public_key() == *key))
                .count()
        })
    }
}

#[cfg(test)]
mod tests {
    //! Four of these networks on this computer, without a driver, a State or a signing record. So
    //! nothing here votes or makes a block. The keys and both networks are invented.

    use super::*;
    use iroha_config::parameters::actual::{Root, SoranetPuzzle};
    use iroha_config_base::toml::TomlSource;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1;
    use iroha_p2p::peer::{handshake_error_verify, handshake_ms_count};
    use std::{
        net::{Ipv4Addr, TcpListener},
        num::NonZeroU32,
        time::Instant,
    };
    use tempfile::TempDir;

    const NETWORK: [u8; 32] = [0x51; 32];
    const OTHER: [u8; 32] = [0x61; 32];
    /// The time for one step. Then the test ends and says what it saw.
    const LIMIT: Duration = Duration::from_mins(1);
    const PAUSE: Duration = Duration::from_millis(50);

    /// The network of one seat, and the folder that it uses as RUN.
    struct Open {
        mesh: Mesh,
        _run: TempDir,
    }

    fn invented(seed: u8) -> KeyPair {
        KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal)
    }

    /// Start the network of the member with this key as `vote` does. Only the keys, the address and
    /// the cost of the puzzle are not those of a real node.
    fn open(
        key: &KeyPair,
        network: [u8; 32],
        committee: &[PublicKey; 4],
        addresses: &[SocketAddr; 4],
    ) -> Result<Open> {
        let example =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../iroha_config/tests/fixtures/base.toml");
        let source = TomlSource::from_file(example).map_err(|error| format!("{error:?}"))?;
        let mut config = Root::from_toml_source(source).map_err(|error| format!("{error:?}"))?;
        config.common.key_pair = key.clone();
        config.common.soranet_transport_key_pair =
            KeyPair::from_seed(key.public_key().to_bytes().1.to_vec(), Algorithm::Ed25519);
        // The puzzle of a real node takes 64 MiB for each connection. Here it only has to be there.
        let number = |value| NonZeroU32::new(value).unwrap();
        let pow = &mut config.network.soranet_handshake.pow;
        pow.difficulty = 1;
        pow.puzzle = SoranetPuzzle::new(number(4 * 1024), number(1), number(1));
        let position = committee
            .iter()
            .position(|member| member == key.public_key())
            .unwrap();
        let seat = Seat { config, position };
        let run = tempfile::tempdir()?;
        let folder = run.path().canonicalize()?;
        let mesh = Mesh::start(&seat, network, committee, addresses, &folder)?;
        Ok(Open { mesh, _run: run })
    }

    /// Four ports of this computer that nobody uses. The system chooses them.
    fn free() -> [SocketAddr; 4] {
        let held = [(); 4].map(|()| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap());
        held.each_ref().map(|one| one.local_addr().unwrap())
    }

    /// Start all four. Another program can take a free port first. Then others are tried.
    fn four(keys: &[KeyPair; 4], committee: &[PublicKey; 4]) -> ([SocketAddr; 4], Vec<Open>) {
        for _ in 0..5 {
            let addresses = free();
            let started: Result<Vec<Open>> = keys
                .iter()
                .map(|key| open(key, NETWORK, committee, &addresses))
                .collect();
            match started {
                Ok(seats) => return (addresses, seats),
                Err(error) => eprintln!("{error}. Trying other ports."),
            }
        }
        panic!("the four networks do not start");
    }

    /// Look again and again until `look` says that the step is done. It also says what it sees.
    fn until(step: &str, mut look: impl FnMut() -> (bool, String)) {
        let start = Instant::now();
        loop {
            let (done, seen) = look();
            let took = start.elapsed();
            if done {
                eprintln!("{step}: after {} ms, {seen}", took.as_millis());
                return;
            }
            assert!(took < LIMIT, "{step}: not in {LIMIT:?}. Last seen: {seen}");
            std::thread::sleep(PAUSE);
        }
    }

    /// How many of the four each open seat sees, in the order of the seats.
    fn connected(seats: &[Open], committee: &[PublicKey; 4]) -> Vec<usize> {
        let of = |(own, seat): (usize, &Open)| seat.mesh.connected(committee, own);
        seats.iter().enumerate().map(of).collect()
    }

    /// Ruling 63. The four seats find each other. A fifth key does not get in, even with a valid
    /// signature for the right network, and the right key does not get in from another network.
    /// Both listen on the address of the missing seat, so each side dials the other one.
    #[test]
    fn only_the_four_keys_of_one_network_connect() {
        assert!(![NETWORK, OTHER].contains(&TAIRA_NETWORK_ID_V1));
        let keys = [31, 32, 33, 34].map(invented);
        let committee = keys.each_ref().map(|key| key.public_key().clone());
        let (addresses, mut seats) = four(&keys, &committee);
        until("four seats connect", || {
            let seen = connected(&seats, &committee);
            (seen == [4; 4], format!("connected: {seen:?}"))
        });

        drop(seats.pop());
        until("the fourth seat is gone", || {
            let seen = connected(&seats, &committee);
            (seen == [3; 3], format!("connected: {seen:?}"))
        });
        // No look from here on may show one of the three a peer that is not one of the three.
        let refused = |seats: &[Open], since: u64| {
            for seat in seats {
                seat.mesh.network.online_peers(|online| {
                    for peer in online {
                        let key = peer.id().public_key();
                        assert!(committee[..3].contains(key), "{key} got in");
                    }
                });
            }
            handshake_error_verify() - since
        };

        let fifth = invented(35);
        let mut wrong = committee.clone();
        wrong[3] = fifth.public_key().clone();
        let (errors, complete) = (handshake_error_verify(), handshake_ms_count());
        let stranger = open(&fifth, NETWORK, &wrong, &addresses).unwrap();
        until("a fifth key is refused", || {
            let refused = refused(&seats, errors);
            // Its own calls reach the comparison of the keys: its signature is good.
            let complete = handshake_ms_count() - complete;
            let seen = format!("{refused} handshakes refused, {complete} complete");
            (refused >= 3 && complete >= 2, seen)
        });
        drop(stranger);

        let errors = handshake_error_verify();
        let foreign = open(&keys[3], OTHER, &committee, &addresses).unwrap();
        until("another network is refused", || {
            let refused = refused(&seats, errors);
            assert_eq!(foreign.mesh.connected(&committee, 3), 1);
            // Up to three can be late ones of the step before. Each seat tries again and again.
            (refused >= 6, format!("{refused} handshakes refused"))
        });
        drop(foreign);

        // The same place and key with the right network: so nothing else kept the two out.
        seats.push(open(&keys[3], NETWORK, &committee, &addresses).unwrap());
        until("the fourth seat comes back", || {
            let seen = connected(&seats, &committee);
            (seen == [4; 4], format!("connected: {seen:?}"))
        });
    }
}
