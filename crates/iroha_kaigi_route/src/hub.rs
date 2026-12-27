//! Fan-out of opaque media between the members of a call.
//!
//! A hub serves relays over TLS WebSockets, one connection for each member's session. It admits a
//! session when its own grant, the issuer's ticket, the relay's proof and the holder's proof all
//! hold, and when it has durably consumed the ticket. The session then sends and receives payloads
//! the hub cannot open, under a label that means nothing outside the channel.
//!
//! The hub never waits for a receiver. Each session has a bounded queue for control payloads and
//! one for media. Media that does not fit replaces the oldest media, and the receiver learns how
//! much it lost. A receiver that cannot take its control payloads loses its session. All queues
//! together are bounded as well, and channels share that bound: a call that queues too much loses
//! its own slowest receivers and none of another call's.
use crate::clock::Clock;
use channel::Channels;
use handshakes::Handshakes;
use iroha_crypto::soranet::replay::{
    PersistentReplayLedger, ReplayInsertStatus, ReplayLedgerError, ReplayLedgerLimits,
};
use iroha_data_model::soranet::kaigi_route::{KAIGI_ROUTE_OPEN_WINDOW_MAX_MS_V1, KaigiRouteError};
use iroha_fs::PrivateDirectory;
use parking_lot::Mutex;
use revocations::Revocations;
use rustls::ServerConfig;
use std::{io, net::SocketAddr, path::Path, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpSocket},
    sync::watch,
    task::JoinSet,
    time::{MissedTickBehavior, interval, sleep, timeout},
};
use tokio_rustls::TlsAcceptor;

mod channel;
pub mod config;
mod handshakes;
mod identity;
mod limits;
mod memory;
mod outbox;
mod rate;
mod revocations;
mod session;

pub use identity::{GrantTerms, HubIdentity};
pub use limits::{HubLimits, QueueLimit, SendRate};

const TICKETS_NAMESPACE: &[u8] = b"iroha.soranet.kaigi.hub.tickets.v1";
const TICKETS_FILE: &str = "tickets.norito";
const REVOCATIONS_DIRECTORY: &str = "revocations";
// Covers the ordinary corrections of a synchronised clock. Tickets still pass with this lead.
const MAX_CLOCK_LEAD_MS: u64 = 30_000;
const FORGET_INTERVAL: Duration = Duration::from_secs(60);
const LISTEN_BACKLOG: u32 = 1_024;
// What the kernel holds for a relay that reads slowly. The hub's own queue decides beyond it.
const SOCKET_SEND_BYTES: u32 = 256 * 1_024;
// Pause after a failed accept, which usually means that the process is out of descriptors.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// Why a hub cannot start or issue a grant.
#[derive(Debug, thiserror::Error)]
pub enum HubError {
    /// A limit is zero or too small for one protocol record.
    #[error("Kaigi hub limit `{0}` is out of range")]
    Limit(&'static str),
    /// The key, state directory or socket is unusable.
    #[error("Kaigi hub storage or socket failed: {0}")]
    Io(#[from] io::Error),
    /// The ledger of consumed tickets is unusable.
    #[error("Kaigi hub ticket ledger failed: {0}")]
    Tickets(#[from] ReplayLedgerError),
    /// The ledger has seen a much later time than the clock shows, and would call every honest
    /// ticket expired until then.
    #[error(
        "the ticket ledger of this Kaigi hub has seen a time more than 30 s ahead of the present \
         clock. If the present clock is wrong, correct it. Otherwise follow \"Operation\" in \
         specs/soranet/kaigi_over_soranet.md"
    )]
    ClockWentBack,
    /// A credential is invalid.
    #[error(transparent)]
    Credential(#[from] KaigiRouteError),
}

/// Channels whose grant has not expired, and sessions live in them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubStatus {
    /// Channels held.
    pub channels: usize,
    /// Sessions admitted, including those still proving their key.
    pub sessions: usize,
    /// Bytes waiting for all sessions, as [`HubLimits::queued_bytes`] counts them.
    pub queued_bytes: usize,
}

struct Shared {
    identity: HubIdentity,
    limits: HubLimits,
    clock: Clock,
    channels: Channels,
    tickets: Arc<Mutex<PersistentReplayLedger>>,
    stop: watch::Sender<bool>,
}

impl Shared {
    async fn stopping(&self) {
        // The sender lives in `self`, so this waits for the value.
        let _ = self.stop.subscribe().wait_for(|stop| *stop).await;
    }
}

/// One hub: an identity, its durable state and its live channels.
#[derive(Clone)]
pub struct Hub {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Hub")
            .field("identity", &self.shared.identity)
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl Hub {
    /// Open the hub's state below `state_dir`, an owner-private directory of its own.
    ///
    /// The directory records consumed tickets and the latest revocation of every channel. One
    /// process at a time can hold it. Losing it allows tickets issued in the last two minutes to
    /// be used again and forgets revocations.
    ///
    /// # Errors
    /// Rejects limits out of range and unusable state. A hub never starts without its state, or
    /// with state from a clock that was far ahead.
    pub fn open(
        identity: HubIdentity,
        limits: HubLimits,
        state_dir: &Path,
    ) -> Result<Self, HubError> {
        Self::open_at(identity, limits, state_dir, Clock::System)
    }

    pub(crate) fn open_at(
        identity: HubIdentity,
        limits: HubLimits,
        state_dir: &Path,
        clock: Clock,
    ) -> Result<Self, HubError> {
        limits.check().map_err(HubError::Limit)?;
        let now_ms = clock.now_ms();
        let state_dir = std::path::absolute(state_dir)?;
        PrivateDirectory::open_or_create(&state_dir)?;
        // The ledger's lock comes first. It keeps a second process out of both stores.
        let tickets = PersistentReplayLedger::load(
            state_dir.join(TICKETS_FILE),
            &[TICKETS_NAMESPACE, identity.public_key()].concat(),
            ReplayLedgerLimits::new(limits.max_tickets, KAIGI_ROUTE_OPEN_WINDOW_MAX_MS_V1)?,
            now_ms,
        )?;
        let within_lead = now_ms.saturating_add(MAX_CLOCK_LEAD_MS + 1);
        if tickets.preflight(&[0; 32], within_lead, now_ms) == ReplayInsertStatus::Expired {
            return Err(HubError::ClockWentBack);
        }
        // This drops expired revocations. The ledger has recorded the time by now, as it must before
        // `Channels::forget_expired`.
        let tickets = Arc::new(Mutex::new(tickets));
        let (revocations, stored) = Revocations::open(
            &state_dir.join(REVOCATIONS_DIRECTORY),
            identity.public_key(),
            limits.max_channels,
            now_ms,
        )?;
        let channels = Channels::new(&limits, Arc::clone(&tickets), revocations, stored)?;
        Ok(Self {
            shared: Arc::new(Shared {
                identity,
                limits,
                clock,
                channels,
                tickets,
                stop: watch::Sender::new(false),
            }),
        })
    }

    /// Present load. It names no channel, session or member.
    #[must_use]
    pub fn status(&self) -> HubStatus {
        let (channels, sessions) = self.shared.channels.count();
        HubStatus {
            channels,
            sessions,
            queued_bytes: self.shared.channels.queued_bytes(),
        }
    }

    /// Listen on `address` with a bounded kernel buffer for each relay connection.
    ///
    /// # Errors
    /// Reports an address that cannot be used. Needs a Tokio runtime.
    pub fn listen(address: SocketAddr) -> io::Result<TcpListener> {
        let socket = match address {
            SocketAddr::V4(_) => TcpSocket::new_v4()?,
            SocketAddr::V6(_) => TcpSocket::new_v6()?,
        };
        // A restarted hub takes its port back at once. On Windows this would share the port.
        #[cfg(unix)]
        socket.set_reuseaddr(true)?;
        // Accepted connections inherit it.
        socket.set_send_buffer_size(SOCKET_SEND_BYTES)?;
        socket.bind(address)?;
        socket.listen(LISTEN_BACKLOG)
    }

    /// Serve relays until `shutdown` resolves, then end every session with
    /// [`KaigiRouteCloseV1::Unavailable`] and return.
    ///
    /// Members of an ended session can move to another relay or wait for the hub to return. This
    /// stops every clone of the hub. Open its state again to serve again.
    ///
    /// [`KaigiRouteCloseV1::Unavailable`]:
    ///     iroha_data_model::soranet::kaigi_route::KaigiRouteCloseV1::Unavailable
    pub async fn serve(
        &self,
        listener: TcpListener,
        tls: Arc<ServerConfig>,
        shutdown: impl Future<Output = ()> + Send,
    ) {
        let hub = &self.shared;
        let tls = TlsAcceptor::from(tls);
        let handshakes = Handshakes::new(hub.limits.max_handshakes);
        let mut connections = JoinSet::new();
        let mut forget = interval(FORGET_INTERVAL);
        forget.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut shutdown = std::pin::pin!(shutdown);
        loop {
            let accept = async {
                // Waiting connections stay in the listener's bounded backlog.
                let permit = handshakes.free().await;
                (permit, listener.accept().await)
            };
            tokio::select! {
                () = &mut shutdown => break,
                Some(_) = connections.join_next() => {}
                _ = forget.tick() => {
                    drop(hub.channels.forget_expired(hub.clock.now_ms()));
                }
                accepted = accept => match accepted {
                    (Ok(permit), Ok((tcp, relay))) => {
                        // The connection closes at once if its address has too many already.
                        if let Some(place) = handshakes.take(permit, relay.ip()) {
                            connections.spawn(session::serve(
                                Arc::clone(hub),
                                tls.clone(),
                                tcp,
                                place,
                            ));
                        }
                    }
                    (_, Err(error)) => {
                        tracing::warn!(%error, "the Kaigi hub could not accept a connection");
                        sleep(ACCEPT_PAUSE).await;
                    }
                    // The semaphore is never closed.
                    (Err(_), _) => break,
                },
            }
        }
        drop(listener);
        hub.stop.send_replace(true);
        let ended = async { while connections.join_next().await.is_some() {} };
        if timeout(2 * hub.limits.close_timeout, ended).await.is_err() {
            tracing::warn!("some Kaigi hub connections did not end in time");
        }
    }
}
