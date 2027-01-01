//! One-way startup barrier for the validators' loopback TCP endpoints.
//!
//! Reserve every advertised address before boot, but listen only when all stores
//! are ready. Native P2P owns retries, handshakes and all protocol traffic.

use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
};

use eyre::{Result, ensure};
use iroha_config::base::toml::WriteExt as _;
use iroha_model_base::peer::PeerId;
use iroha_primitives::addr::SocketAddr as PeerAddress;
use iroha_test_network::{Network, NetworkPeer, fslock_ports::AllocatedPort};
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpSocket, TcpStream},
    runtime::Handle,
    task::JoinSet,
};
use toml::Table;

struct Route {
    id: PeerId,
    advertised: SocketAddr,
    target: SocketAddr,
    _lease: AllocatedPort,
}

/// Each listener owns its forwarding tasks. Dropping either join set cancels
/// all of its children, including idle connections waiting for another byte.
pub(super) struct Partition {
    listeners: JoinSet<()>,
    pending: Vec<TcpSocket>,
    routes: Vec<Route>,
    runtime: Handle,
}

impl Partition {
    pub(super) fn new(network: &Network) -> Result<Self> {
        let runtime = Handle::try_current()?;
        ensure!(
            network.all_peers().count() == network.validators().len(),
            "the startup barrier requires a validator-only network"
        );
        let mut pending = Vec::new();
        let mut routes = Vec::new();
        for peer in network.validators() {
            let target = peer.p2p_address().to_string().parse::<SocketAddr>()?;
            ensure!(target.ip().is_loopback(), "expected a local P2P endpoint");
            let (lease, socket) = reserve_forwarder(AllocatedPort::new())?;
            let advertised = socket.local_addr()?;
            pending.push(socket);
            routes.push(Route {
                id: peer.id(),
                advertised,
                target,
                _lease: lease,
            });
        }
        Ok(Self {
            listeners: JoinSet::new(),
            pending,
            routes,
            runtime,
        })
    }

    /// Append after the ordinary network layers. Preserve the validator IDs,
    /// proof-of-possession roster, daemon bind addresses and Torii endpoints.
    pub(super) fn layer(&self, peer: &NetworkPeer) -> Table {
        let id = peer.id();
        let local = self
            .routes
            .iter()
            .find(|route| route.id == id)
            .expect("validator must have its own startup route");
        let trusted = self
            .routes
            .iter()
            .map(|route| {
                format!(
                    "{}@{}",
                    route.id,
                    PeerAddress::from(route.advertised).to_literal()
                )
            })
            .collect::<Vec<_>>();
        Table::new()
            .write(
                ["network", "public_address"],
                PeerAddress::from(local.advertised).to_literal(),
            )
            .write(["trusted_peers"], trusted)
    }

    /// Make every route available exactly once, without restarting a validator.
    pub(super) fn heal(&mut self) -> Result<()> {
        ensure!(!self.pending.is_empty(), "startup barrier already released");
        let _entered = self.runtime.enter();
        let listeners = self
            .pending
            .drain(..)
            .map(|socket| socket.listen(128))
            .collect::<io::Result<Vec<_>>>()?;
        for (listener, route) in listeners.into_iter().zip(&self.routes) {
            self.listeners.spawn(serve(listener, route.target));
        }
        Ok(())
    }
}

/// A file lease keeps other test peers away, but an unrelated socket can
/// claim the port after the allocator closes its probe. Publish only a port
/// whose actual forwarding socket is already bound.
fn reserve_forwarder(mut lease: AllocatedPort) -> io::Result<(AllocatedPort, TcpSocket)> {
    const MAX_BIND_RETRIES: usize = 8;
    let mut busy = Vec::new();
    loop {
        let socket = TcpSocket::new_v4()?;
        match socket.bind((Ipv4Addr::LOCALHOST, *lease).into()) {
            Ok(()) => return Ok((lease, socket)),
            Err(error)
                if error.kind() == io::ErrorKind::AddrInUse && busy.len() < MAX_BIND_RETRIES =>
            {
                // Keep each rejected lease so the next probe must try a different port.
                busy.push(lease);
                lease = AllocatedPort::new();
            }
            Err(error) => return Err(error),
        }
    }
}

async fn serve(listener: TcpListener, target: SocketAddr) {
    let mut connections: JoinSet<io::Result<()>> = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((client, _)) => {
                    connections.spawn(forward(client, target));
                }
                Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => continue,
                Err(error) => {
                    eprintln!("P2P listener for {target} failed: {error}");
                    return;
                }
            },
            Some(result) = connections.join_next() => {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) if matches!(error.kind(), io::ErrorKind::BrokenPipe
                        | io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionRefused) => {}
                    Ok(Err(error)) => eprintln!("P2P forwarding to {target} failed: {error}"),
                    Err(error) => eprintln!("P2P task for {target} failed: {error}"),
                }
            }
        }
    }
}

async fn forward(mut client: TcpStream, target: SocketAddr) -> io::Result<()> {
    let mut upstream = TcpStream::connect(target).await?;
    client.set_nodelay(true)?;
    upstream.set_nodelay(true)?;
    copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}

#[tokio::test]
async fn startup_route_recovers_when_another_socket_claims_the_leased_port() -> io::Result<()> {
    // Reproduce a bind between the allocator's probe and the actual route.
    let first = AllocatedPort::new();
    let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, *first)).await?;
    let (lease, socket) = reserve_forwarder(first)?;
    let address = socket.local_addr()?;
    assert_ne!(address, occupied.local_addr()?);
    assert_eq!(address, SocketAddr::from((Ipv4Addr::LOCALHOST, *lease)));
    assert!(TcpStream::connect(address).await.is_err());
    let listener = socket.listen(1)?;
    let _client = TcpStream::connect(address).await?;
    assert_eq!(listener.local_addr()?, address);
    Ok(())
}

#[test]
fn startup_routes_publish_only_forwarders_and_preserve_duplex_bytes() -> Result<()> {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    iroha_test_network::init_instruction_registry();
    let (network, runtime) = integration_tests::sandbox::build_network_blocking_or_skip(
        iroha_test_network::NetworkBuilder::new().with_peers(4),
        "startup_routes_publish_only_forwarders_and_preserve_duplex_bytes",
    )
    .ok_or_else(|| eyre::eyre!("startup route test requires loopback sockets"))?;
    let mut barrier = {
        let _entered = runtime.enter();
        Partition::new(&network)?
    };
    let targets = runtime.block_on(async {
        let mut targets = Vec::new();
        for (peer, route) in network.validators().iter().zip(&barrier.routes) {
            let layer = barrier.layer(peer);
            let advertised = PeerAddress::from(route.advertised).to_literal();
            assert_eq!(
                layer["network"]["public_address"].as_str(),
                Some(advertised.as_str())
            );
            assert!(layer["network"].get("address").is_none());
            let trusted = layer["trusted_peers"].as_array().unwrap();
            assert_eq!(trusted.len(), 4);
            for (entry, destination) in trusted.iter().zip(&barrier.routes) {
                let address = PeerAddress::from(destination.advertised).to_literal();
                assert_eq!(
                    entry.as_str().unwrap(),
                    format!("{}@{address}", destination.id)
                );
            }
            targets.push(TcpListener::bind(route.target).await?);
            assert!(TcpStream::connect(route.advertised).await.is_err());
        }
        io::Result::Ok(targets)
    })?;
    barrier.heal()?;
    ensure!(barrier.heal().is_err(), "startup barrier reopened twice");
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            for (target, route) in targets.iter().zip(&barrier.routes) {
                let mut client = TcpStream::connect(route.advertised).await?;
                let (mut server, _) = target.accept().await?;
                client.write_all(&[0, 255, 1]).await?;
                client.shutdown().await?;
                let mut bytes = Vec::new();
                server.read_to_end(&mut bytes).await?;
                assert_eq!(bytes, [0, 255, 1]);
                server.write_all(&[254, 0]).await?;
                server.shutdown().await?;
                bytes.clear();
                client.read_to_end(&mut bytes).await?;
                assert_eq!(bytes, [254, 0]);
            }
            let address = barrier.routes[0].advertised;
            let mut client = TcpStream::connect(address).await?;
            let (mut server, _) = targets[0].accept().await?;
            drop(barrier);
            let mut byte = [0];
            assert_eq!(client.read(&mut byte).await?, 0);
            assert_eq!(server.read(&mut byte).await?, 0);
            assert!(TcpStream::connect(address).await.is_err());
            io::Result::Ok(())
        })
        .await?
    })?;
    Ok(())
}
