//! Private-read service: three-hop reads of public SoraFS content.
//!
//! The service has its own UDP socket, ALPN, TLS key and ticket ledger. The
//! general relay listener never reaches it, nor the reverse. Every connection
//! carries one circuit. The first byte names the hop role, and the approved
//! directory decides whether this relay may serve it.
//!
//! Logs and counters carry no peer address, neighbour identity, hop role, requested
//! content or circuit identifier. A warning names a pin that the operator stored and
//! that does not verify.
//!
//! [`start`] refuses to bind while the QUIC transport awaits qualification.
use crate::{
    config::{ConfigError, PrivateReadConfig, RelayConfig, read_bounded_direct_regular_file},
    error::RelayError,
    metrics::PrivateReadMetrics,
    runtime::RelayRuntime,
    store_clock, udp_socket,
};
use feed::Feed;
use iroha_crypto::{Algorithm, KeyPair, PrivateKey, soranet::replay::ReplayLedgerLimits};
use iroha_fs::PrivateDirectory;
use pending::{Pending, PendingSlot};
use pins::Pins;
use quinn::{Endpoint, Incoming, VarInt};
use rustls::RootCertStore;
use sorafs_orchestrator::soranet::circuit::{
    Hop, MAX_TICKET_TTL, ReadRelay, ReadRelayLimits, RelayTarget,
    quic::{self, ReadConnector, ReadIdentity, ReadStream, accept},
};
use std::{
    future::Future,
    io,
    net::{IpAddr, SocketAddr},
    num::NonZeroUsize,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Semaphore, watch},
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tracing::{info, warn};

mod feed;
mod pending;
mod pins;

/// Time for a peer's TLS handshake and first bytes.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Time for the last close frames.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
/// Time for the directory feed to finish a refresh and release its files.
const FEED_TIMEOUT: Duration = Duration::from_secs(5);
const LEDGER: &str = "tickets.nrt";
const DIRECTORY: &str = "directory";

type Lookup = Pin<Box<dyn Future<Output = io::Result<Vec<IpAddr>>> + Send>>;

/// The UDP endpoints and the name lookup of one service.
struct Sockets {
    inbound: Endpoint,
    outbound: Endpoint,
    resolve: fn(String) -> Lookup,
}

struct Shared {
    relay: Arc<ReadRelay>,
    pins: Arc<Pins>,
    connector: ReadConnector,
    resolve: fn(String) -> Lookup,
    metrics: Arc<PrivateReadMetrics>,
}

/// Verified settings, keys and durable state of a service without its sockets.
struct Prepared {
    config: PrivateReadConfig,
    identity: Arc<ReadIdentity>,
    roots: RootCertStore,
    relay: Arc<ReadRelay>,
    pins: Arc<Pins>,
    feed: Feed,
}

/// A running private-read service. Dropping it ends every circuit at once.
pub struct PrivateReads {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
    address: SocketAddr,
}

/// Start the service if the configuration has one.
///
/// # Errors
/// Refuses while the QUIC transport awaits qualification, before anything is
/// opened. Otherwise reports unusable settings, keys, state or sockets.
pub fn start(
    config: &RelayConfig,
    metrics: Arc<PrivateReadMetrics>,
) -> Result<Option<PrivateReads>, RelayError> {
    let Some(settings) = &config.private_read else {
        return Ok(None);
    };
    crate::runtime::validate_shipping_quinn_dependency()?;
    let prepared = Prepared::open(settings, config)?;
    let sockets = Sockets {
        inbound: prepared.bind()?,
        outbound: quic::client_endpoint()?,
        resolve: |name| Box::pin(quic::resolve(name)),
    };
    prepared.serve(sockets, metrics).map(Some)
}

/// Wait until a configured service ends. Never returns without one.
pub async fn ended(reads: &mut Option<PrivateReads>) {
    match reads {
        Some(reads) => reads.ended().await,
        None => std::future::pending().await,
    }
}

fn invalid(message: impl Into<String>) -> RelayError {
    RelayError::Config(ConfigError::PrivateRead(message.into()))
}

fn count(value: usize) -> Result<NonZeroUsize, RelayError> {
    NonZeroUsize::new(value).ok_or_else(|| invalid("limits must be positive"))
}

fn identity_keys(config: &RelayConfig) -> Result<(Arc<KeyPair>, Arc<KeyPair>), RelayError> {
    let handshake = config
        .handshake
        .as_ref()
        .ok_or_else(|| invalid("a relay identity is required"))?;
    let (mut ed25519, mut mldsa) = handshake.manifest_secrets()?.into_private_keys();
    let pair = |algorithm, bytes: &[u8]| {
        PrivateKey::from_bytes(algorithm, bytes)
            .map_err(iroha_crypto::Error::from)
            .and_then(KeyPair::from_private_key)
            .map(Arc::new)
            .map_err(|error| RelayError::Crypto(format!("invalid relay identity key: {error}")))
    };
    let pairs = (
        pair(Algorithm::Ed25519, &ed25519),
        pair(Algorithm::MlDsa, &mldsa),
    );
    zeroize::Zeroize::zeroize(&mut ed25519);
    crate::config::clear_sensitive_bytes(&mut mldsa);
    Ok((pairs.0?, pairs.1?))
}

/// Open the ledger of spent tickets, which must survive every restart. Only a directory without
/// any state enrolls. Otherwise a lost ledger is an error to repair.
fn open_relay(
    ed25519: Arc<KeyPair>,
    mldsa: Arc<KeyPair>,
    state_path: &Path,
    limits: ReadRelayLimits,
) -> Result<ReadRelay, RelayError> {
    let state = PrivateDirectory::open_or_create(state_path)?;
    let ledger = state_path.join(LEDGER);
    let relay = if state.entries(16)?.is_empty() {
        ReadRelay::create(ed25519, mldsa, &ledger, limits)
    } else {
        ReadRelay::resume(ed25519, mldsa, &ledger, limits)
    }
    .map_err(|error| {
        invalid(format!(
            "ticket ledger `{}` cannot be opened: {error}",
            ledger.display()
        ))
    })?;
    store_clock::check("private-read ticket ledger", relay.ticket_clock_lead()?)
        .map_err(invalid)?;
    Ok(relay)
}

impl Prepared {
    fn open(settings: &PrivateReadConfig, config: &RelayConfig) -> Result<Self, RelayError> {
        settings.validate()?;
        let identity = Arc::new(ReadIdentity::new(
            RelayRuntime::load_certificates(&settings.tls_certificate_path)?,
            RelayRuntime::load_private_key(&settings.tls_private_key_path)?,
        )?);
        let roots = quic::tls_roots(&read_bounded_direct_regular_file(
            &settings.tls_roots_path,
            quic::MAX_ROOTS_BYTES,
            "private-read TLS authorities",
        )?)?;
        let (ed25519, mldsa) = identity_keys(config)?;
        let limits = ReadRelayLimits {
            streams: count(settings.max_circuits)?,
            verifications: count(settings.max_verifications)?,
            ledger: ReplayLedgerLimits::new(
                settings.ticket_ledger_entries,
                MAX_TICKET_TTL.as_millis() as u64,
            )
            .map_err(|error| invalid(error.to_string()))?,
        };
        let relay = Arc::new(open_relay(ed25519, mldsa, &settings.state_path, limits)?);
        let pins = Arc::new(Pins::new(
            settings.pins_path.clone(),
            settings
                .max_pin_bytes()
                .ok_or_else(|| invalid("max_pin_mib is not addressable"))?,
        ));
        let feed = Feed::open(
            &settings.directory_path,
            (settings.network_id, settings.chain_id.clone()),
            settings.state_path.join(DIRECTORY),
            Arc::clone(&identity),
            Arc::clone(&relay),
            Arc::clone(&pins),
        )
        .map_err(|error| invalid(format!("relay directory cannot be followed: {error}")))?;
        Ok(Self {
            config: settings.clone(),
            identity,
            roots,
            relay,
            pins,
            feed,
        })
    }

    fn bind(&self) -> Result<Endpoint, RelayError> {
        udp_socket::listen(self.identity.server_config(), self.config.listen_addr()?)
            .map_err(|error| RelayError::Quic(error.to_string()))
    }

    // Not gated. Product code reaches it only through `start`.
    fn serve(
        self,
        sockets: Sockets,
        metrics: Arc<PrivateReadMetrics>,
    ) -> Result<PrivateReads, RelayError> {
        let circuits = self.config.max_circuits;
        let shared = Arc::new(Shared {
            connector: ReadConnector::new(
                sockets.outbound,
                self.roots,
                count(circuits)?,
                // Connections that are still draining count as open.
                count(2 * circuits)?,
            )?,
            relay: self.relay,
            pins: self.pins,
            resolve: sockets.resolve,
            metrics,
        });
        let address = sockets
            .inbound
            .local_addr()
            .map_err(|error| RelayError::Quic(error.to_string()))?;
        let (stop, stopping) = watch::channel(false);
        let listener = Listener {
            endpoint: sockets.inbound,
            slots: Arc::new(Semaphore::new(circuits)),
            pending: Pending::new(self.config.max_pending, self.config.max_pending_per_source),
            shared,
            circuits: JoinSet::new(),
        };
        info!(listen = %address, "private-read service started");
        Ok(PrivateReads {
            stop,
            task: tokio::spawn(listener.run(
                self.feed,
                Duration::from_secs(self.config.poll_secs),
                Duration::from_secs(self.config.drain_secs),
                stopping,
            )),
            address,
        })
    }
}

impl PrivateReads {
    /// Address of the listener.
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    /// Wait until the service ends. Without [`Self::stop`] that is a failure.
    pub async fn ended(&mut self) {
        // A finished task may have been awaited before.
        if !self.task.is_finished() {
            let _ = (&mut self.task).await;
        }
    }

    /// Admit nothing more. Open circuits have the configured drain time from now.
    pub fn start_drain(&self) {
        self.stop.send_replace(true);
    }

    /// Admit nothing more, let open circuits finish within the configured drain
    /// time and release all durable state.
    pub async fn stop(mut self) {
        self.start_drain();
        self.ended().await;
    }

    /// A service that does only what `work` does. `work` learns when it is told to drain.
    #[cfg(test)]
    pub(crate) fn stand_in<W>(work: impl FnOnce(watch::Receiver<bool>) -> W) -> Self
    where
        W: Future<Output = ()> + Send + 'static,
    {
        let (stop, stopping) = watch::channel(false);
        Self {
            stop,
            task: tokio::spawn(work(stopping)),
            address: SocketAddr::from(([127, 0, 0, 1], 0)),
        }
    }
}

impl Drop for PrivateReads {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Wait for the feed, but not for ever. A read from a dead disk cannot be cancelled.
async fn released(feed: JoinHandle<()>) -> bool {
    timeout(FEED_TIMEOUT, feed).await.is_ok()
}

struct Listener {
    endpoint: Endpoint,
    slots: Arc<Semaphore>,
    pending: Arc<Pending>,
    shared: Arc<Shared>,
    circuits: JoinSet<()>,
}

impl Listener {
    async fn run(
        mut self,
        feed: Feed,
        poll: Duration,
        drain: Duration,
        mut stop: watch::Receiver<bool>,
    ) {
        let (end_feed, ending) = watch::channel(false);
        let mut feed = tokio::spawn(feed.run(poll, ending));
        let mut feeding = true;
        loop {
            tokio::select! {
                _ = stop.wait_for(|stopped| *stopped) => break,
                _ = &mut feed => {
                    // Without it a revocation would never arrive.
                    warn!("relay directory feed ended");
                    feeding = false;
                    break;
                }
                Some(_) = self.circuits.join_next() => {}
                incoming = self.endpoint.accept() => {
                    let Some(incoming) = incoming else { break };
                    self.admit(incoming);
                }
            }
        }
        self.endpoint.set_server_config(None);
        let finished = timeout(drain, async {
            while self.circuits.join_next().await.is_some() {}
        })
        .await
        .is_ok();
        // Dropping a circuit closes its connection with the failure code.
        self.circuits.shutdown().await;
        self.endpoint.close(VarInt::from_u32(1), b"");
        let _ = timeout(CLOSE_TIMEOUT, self.endpoint.wait_idle()).await;
        end_feed.send_replace(true);
        if feeding && !released(feed).await {
            warn!("the relay directory files did not answer in time");
        }
        info!(finished, "private-read service stopped");
    }

    fn admit(&mut self, incoming: Incoming) {
        // A source counts only after it has shown that it receives at its address.
        if !incoming.remote_address_validated() {
            if let Err(error) = incoming.retry() {
                error.into_incoming().refuse();
            }
            return;
        }
        let source = incoming.remote_address().ip();
        let admitted = Arc::clone(&self.slots)
            .try_acquire_owned()
            .ok()
            .zip(self.pending.acquire(source));
        let Some((slot, pending)) = admitted else {
            self.shared.metrics.record_refused();
            incoming.refuse();
            return;
        };
        let shared = Arc::clone(&self.shared);
        self.circuits.spawn(async move {
            let _slot = slot;
            let ended = shared.circuit(incoming, pending).await;
            if shared
                .metrics
                .observe_ledger_faults(shared.relay.ticket_faults())
            {
                warn!(
                    "the private-read ticket ledger is full or cannot be used, clients are refused"
                );
            }
            shared.metrics.record_ended(ended.is_ok());
        });
    }
}

impl Shared {
    async fn circuit(&self, incoming: Incoming, pending: PendingSlot) -> io::Result<()> {
        let stream = accept(incoming, CONNECT_TIMEOUT).await?;
        let pending = Mutex::new(Some(pending));
        let release = || drop(pending.lock().map(|mut slot| slot.take()));
        self.relay
            .serve_with(
                stream,
                // The source of an inner hop is a relay. One client that has paid
                // must not go on using the share of that relay's other clients.
                |role| {
                    if role != Hop::Entry {
                        release();
                    }
                },
                // The source of an entry hop is the client's own network. It counts
                // until the client has sent everything for the next relay.
                |target| {
                    release();
                    self.extend(target)
                },
                |request| std::future::ready(self.pins.read(request)),
            )
            .await
    }

    async fn extend(&self, target: RelayTarget) -> io::Result<ReadStream> {
        self.connector.connect(target, self.resolve).await
    }
}

/// The ungated service on loopback, for tests here and in other crates.
#[cfg(any(test, feature = "loopback-testing"))]
pub mod loopback {
    use super::*;
    use quic::local;
    use std::net::Ipv4Addr;

    /// Serve on the configured address, which must be a loopback one. The next relay
    /// is reached on 127.0.0.1 and by address only.
    ///
    /// # Errors
    /// Reports unusable settings, keys, state or sockets.
    ///
    /// # Panics
    /// Panics without a `private_read` section or a loopback address.
    pub fn start(
        config: &RelayConfig,
        metrics: Arc<PrivateReadMetrics>,
    ) -> Result<PrivateReads, RelayError> {
        let settings = config.private_read.as_ref().expect("private_read section");
        let prepared = Prepared::open(settings, config)?;
        assert_eq!(settings.listen_addr()?.ip(), Ipv4Addr::LOCALHOST);
        let sockets = Sockets {
            inbound: prepared.bind()?,
            outbound: local::outbound(),
            resolve: |_| Box::pin(std::future::ready(Err(io::ErrorKind::NotFound.into()))),
        };
        prepared.serve(sockets, metrics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::soranet::replay::PersistentReplayLedger;
    use std::time::SystemTime;

    /// Otherwise the service would start and refuse every client until the old time is reached.
    #[test]
    fn a_ticket_ledger_from_a_clock_that_was_ahead_stops_the_start() {
        const DAY: Duration = Duration::from_secs(86_400);
        let pair = |algorithm| Arc::new(KeyPair::try_random_with_algorithm(algorithm).unwrap());
        let (ed25519, mldsa) = (pair(Algorithm::Ed25519), pair(Algorithm::MlDsa));
        let limits = ReadRelayLimits {
            streams: NonZeroUsize::MIN,
            verifications: NonZeroUsize::MIN,
            ledger: ReplayLedgerLimits::new(4, MAX_TICKET_TTL.as_millis() as u64).unwrap(),
        };
        let (_, id) = ed25519.public_key().try_to_bytes().unwrap();
        let namespace = blake3::derive_key("iroha.soranet.private.read.tickets.v1", id);
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        for (lead, starts) in [(Duration::ZERO, true), (DAY, false)] {
            let state = root.join(lead.as_secs().to_string());
            PrivateDirectory::open_or_create(&state).unwrap();
            let seen = SystemTime::UNIX_EPOCH.elapsed().unwrap() + lead;
            let seen = seen.as_millis() as u64;
            let path = state.join(LEDGER);
            drop(PersistentReplayLedger::create_new(
                &path,
                &namespace,
                limits.ledger,
                seen,
            ));
            let opened = open_relay(Arc::clone(&ed25519), Arc::clone(&mldsa), &state, limits);
            match opened {
                Ok(_) => assert!(starts),
                Err(error) => {
                    let error = error.to_string();
                    assert!(!starts, "{error}");
                    assert!(error.contains("private-read ticket ledger"), "{error}");
                    assert!(error.contains("After a wrong clock"), "{error}");
                }
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_does_not_wait_for_a_dead_disk() {
        assert!(released(tokio::spawn(async {})).await);
        assert!(!released(tokio::spawn(std::future::pending())).await);
    }
}
