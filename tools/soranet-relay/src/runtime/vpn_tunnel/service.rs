//! Paid sessions of a relay: admission, resumption, settlement and shutdown.
//!
//! A helper ticket opens one session. The session outlives its circuits until the client closes
//! it or the ticket expires, and only one circuit at a time holds its seat and is metered. A
//! newer authenticated circuit takes the seat over after the older one has stopped and saved its
//! usage, so no byte and no second is charged twice.

use std::{
    collections::HashMap,
    fmt,
    future::Future,
    path::Path,
    sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use iroha_crypto::{KeyPair, PublicKey, soranet::handshake::SORANET_QUIC_ALPN};
use iroha_data_model::soranet::{
    vpn::{VpnFlowLabelV1, VpnHelperTicketError, VpnHelperTicketV1, VpnSignedSessionReceiptV1},
    vpn_session::{
        VpnCircuitEndV1 as CircuitEnd, VpnRelayPinsV1, VpnSessionMessageError, VpnSessionOpenV1,
    },
};
use thiserror::Error;
use tokio::{
    sync::{Mutex, OwnedSemaphorePermit, Semaphore, oneshot, watch},
    time::{Instant, MissedTickBehavior, interval, sleep, timeout},
};
use tracing::{debug, error, info, warn};
use zeroize::Zeroizing;

use super::{
    super::{
        HANDSHAKE_STREAM_TIMEOUT, RelayTransportTrust, absolute_replay_state_path,
        shutdown::RECORDS_DEADLINE, unix_time_ms,
    },
    backend,
    bridge::{self, BridgeError, ClientReader, End, IdleCover},
    ledger::{ClockSkew, CreditLimits, LedgerSnapshot, UsageLedger},
    meter::Meter,
    store::{SessionStore, StoredSession, load_spent_tickets},
    stream::{ClientCell, ProtocolError, TunnelWriter, VpnTunnelIo},
};
use crate::{
    error::RelayError,
    metrics::Metrics,
    vpn::{VpnOverlay, VpnSession},
    vpn_adapter::{VpnAdapter, VpnBridge},
    vpn_settlement::{VpnSettlementArtifact, VpnSettlementEvidence},
};

/// Interval between durable usage records of a circuit.
///
/// A relay that crashes forgets at most the usage since the last record: this interval plus the
/// time of one disk write. The operator bears that loss, never the client.
pub(in crate::runtime) const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(10);
/// Interval between searches for sessions whose ticket has expired.
const EXPIRY_SWEEP_INTERVAL: Duration = Duration::from_secs(5);
/// Longest wait for the previous circuit of a session to stop and save its usage.
const SEAT_LIMIT: Duration = Duration::from_secs(10);
/// Longest wait for the backend to start a session.
///
/// `sora-vpn-backend` may need 10 s to remove the previous tunnel of a client that reconnects, and
/// then it runs its own host commands. A shorter limit would repeat all of that work whenever many
/// clients reconnect at once, for example after a restart of the relay.
const BACKEND_START_LIMIT: Duration = Duration::from_secs(15);

/// Reason for refusing to open or resume a session. No reason names the client.
#[derive(Debug, Error)]
pub(in crate::runtime) enum VpnOpenError {
    #[error(transparent)]
    Ticket(#[from] VpnHelperTicketError),
    #[error(transparent)]
    Message(#[from] VpnSessionMessageError),
    #[error(transparent)]
    ClockSkew(#[from] ClockSkew),
    #[error("the helper ticket is not valid yet")]
    NotYetValid,
    #[error("the relay has no authenticated transport trust")]
    NoTrust,
    #[error("the helper ticket outlives the authenticated relay trust")]
    OutlivesTrust,
    #[error("the helper ticket lifetime exceeds vpn.lease_secs")]
    Lifetime,
    #[error("a circuit with this or a newer attempt already exists for the session")]
    StaleAttempt,
    #[error("the previous circuit of the session did not stop in time")]
    Occupied,
    #[error("the VPN session store failed closed: {0}")]
    Store(String),
}

impl VpnOpenError {
    /// What the client learns about the refusal.
    pub(in crate::runtime) const fn circuit_end(&self) -> CircuitEnd {
        match self {
            Self::Ticket(VpnHelperTicketError::Expired { .. }) => CircuitEnd::Expired,
            Self::Ticket(_)
            | Self::Message(_)
            | Self::NoTrust
            | Self::OutlivesTrust
            | Self::Lifetime => CircuitEnd::TicketRefused,
            Self::ClockSkew(_) | Self::NotYetValid => CircuitEnd::ClockRefused,
            Self::StaleAttempt => CircuitEnd::StaleAttempt,
            Self::Occupied => CircuitEnd::Busy,
            Self::Store(_) => CircuitEnd::StorageUnavailable,
        }
    }
}

/// Life of the durable record of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The session is served or can be resumed.
    Open,
    /// The session ended at this relay time and waits for its settlement.
    Closed { at_ms: u64 },
    /// The record is gone, so nothing may be written for the session any more.
    Settled,
}

/// One admitted helper ticket.
pub(super) struct PaidSession {
    ticket_frame: Zeroizing<Vec<u8>>,
    ticket_issuer: PublicKey,
    ticket: Arc<VpnHelperTicketV1>,
    pub(super) meter: Meter,
    /// Newest admitted attempt. Circuits with a smaller one end.
    pub(super) attempt: watch::Sender<u64>,
    phase: StdMutex<Phase>,
    /// Handed out as a [`Seat`].
    seat: Arc<Semaphore>,
    /// Serializes the durable records, so that an older one never replaces a newer one.
    write_order: Arc<Mutex<()>>,
    saved: StdMutex<LedgerSnapshot>,
}

impl PaidSession {
    fn new(stored: StoredSession, limits: CreditLimits) -> Self {
        let StoredSession {
            ticket_frame,
            ticket_issuer,
            ticket,
            attempt,
            ledger,
            closed_at_ms,
        } = stored;
        let ticket = Arc::new(ticket);
        Self {
            ticket_frame,
            ticket_issuer,
            meter: Meter::new(UsageLedger::restore(
                Arc::clone(&ticket),
                limits,
                ledger.clone(),
            )),
            ticket,
            attempt: watch::Sender::new(attempt),
            phase: StdMutex::new(closed_at_ms.map_or(Phase::Open, |at_ms| Phase::Closed { at_ms })),
            seat: Arc::new(Semaphore::new(1)),
            write_order: Arc::new(Mutex::new(())),
            saved: StdMutex::new(ledger),
        }
    }

    fn snapshot(&self) -> LedgerSnapshot {
        self.meter.ledger().snapshot(Instant::now())
    }

    fn stored(&self) -> StoredSession {
        StoredSession {
            ticket_frame: self.ticket_frame.clone(),
            ticket_issuer: self.ticket_issuer.clone(),
            ticket: (*self.ticket).clone(),
            attempt: *self.attempt.borrow(),
            ledger: self.snapshot(),
            closed_at_ms: match *lock(&self.phase) {
                Phase::Closed { at_ms } => Some(at_ms),
                Phase::Open | Phase::Settled => None,
            },
        }
    }

    fn is_saved(&self) -> bool {
        *lock(&self.saved) == self.snapshot()
    }

    fn is_open(&self) -> bool {
        *lock(&self.phase) == Phase::Open
    }

    /// Whether the session can only be settled, not resumed.
    fn is_over(&self, now_ms: u64) -> bool {
        now_ms >= self.ticket.expires_at_ms || !self.is_open()
    }

    /// Wait until the previous circuit has stopped, and take the right to serve this session.
    pub(super) async fn seat_to_serve(self: &Arc<Self>) -> Result<Seat, VpnOpenError> {
        let permit = timeout(SEAT_LIMIT, Arc::clone(&self.seat).acquire_owned())
            .await
            .map_err(|_| VpnOpenError::Occupied)?
            .expect("the seat semaphore is never closed");
        let seat = Seat {
            session: Arc::clone(self),
            _permit: permit,
        };
        // The previous circuit may have settled the session after this one was admitted. Settling
        // takes the seat, so an open session stays open while this circuit holds it.
        if self.is_open() {
            Ok(seat)
        } else {
            Err(VpnHelperTicketError::Replayed.into())
        }
    }

    /// Take the seat of a session that no circuit is serving.
    fn seat_if_free(self: &Arc<Self>) -> Option<Seat> {
        let permit = Arc::clone(&self.seat).try_acquire_owned().ok()?;
        Some(Seat {
            session: Arc::clone(self),
            _permit: permit,
        })
    }

    /// Write the current state, optionally together with a newer attempt. The write completes
    /// even when the caller is cancelled. A session that is closed is not written any more, which
    /// is an error.
    async fn save(
        self: &Arc<Self>,
        store: &Arc<SessionStore>,
        attempt: Option<u64>,
    ) -> Result<(), VpnOpenError> {
        let order = Arc::clone(&self.write_order).lock_owned().await;
        let (session, store) = (Arc::clone(self), Arc::clone(store));
        blocking(move || {
            let _order = order;
            // The session may have been closed since the caller looked at it.
            if !session.is_open() {
                return Err(VpnHelperTicketError::Replayed.into());
            }
            let mut stored = session.stored();
            if let Some(attempt) = attempt {
                if attempt <= stored.attempt {
                    return Err(VpnOpenError::StaleAttempt);
                }
                stored.attempt = attempt;
            }
            store.update(&stored).map_err(VpnOpenError::Store)?;
            *lock(&session.saved) = stored.ledger;
            session.attempt.send_replace(stored.attempt);
            Ok(())
        })
        .await
    }
}

/// Exclusive right to serve, meter and settle one session.
pub(super) struct Seat {
    session: Arc<PaidSession>,
    _permit: OwnedSemaphorePermit,
}

fn lock<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    // Every critical section in this module replaces plain values and cannot panic halfway.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, VpnOpenError> + Send + 'static,
) -> Result<T, VpnOpenError> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(VpnOpenError::Store(format!("disk worker failed: {error}"))))
}

/// All paid sessions of one relay.
pub(in crate::runtime) struct VpnService {
    overlay: Arc<VpnOverlay>,
    metrics: Arc<Metrics>,
    relay_id: [u8; 32],
    identity: Arc<KeyPair>,
    limits: CreditLimits,
    /// Longest lifetime of a helper ticket.
    lease_ms: u64,
    pub(super) store: Arc<SessionStore>,
    sessions: StdMutex<HashMap<[u8; 16], Arc<PaidSession>>>,
    /// Circuits that have not proved yet that they hold the keys of their own handshake.
    claims: StdMutex<HashMap<[u8; 16], Claim>>,
    /// Serializes admissions of the same and of different tickets.
    admission: Arc<Mutex<()>>,
}

impl fmt::Debug for VpnService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VpnService")
            .field("sessions", &lock(&self.sessions).len())
            .finish_non_exhaustive()
    }
}

struct Claim {
    attempt: u64,
    /// Dropped with the claim, which tells its circuit to give way.
    _displaced: oneshot::Sender<()>,
}

impl VpnService {
    /// Take ownership of the durable state and settle or restore the sessions found there.
    ///
    /// # Errors
    /// Fails when the configuration is incomplete or the durable state cannot be trusted.
    pub(in crate::runtime) fn open(
        overlay: Arc<VpnOverlay>,
        metrics: Arc<Metrics>,
        relay_id: [u8; 32],
        identity: Arc<KeyPair>,
    ) -> Result<Arc<Self>, RelayError> {
        Self::open_at(
            overlay,
            metrics,
            relay_id,
            identity,
            unix_time_ms(SystemTime::now()),
        )
        .map_err(|reason| RelayError::Config(crate::config::ConfigError::Vpn(reason)))
    }

    pub(super) fn open_at(
        overlay: Arc<VpnOverlay>,
        metrics: Arc<Metrics>,
        relay_id: [u8; 32],
        identity: Arc<KeyPair>,
        now_ms: u64,
    ) -> Result<Arc<Self>, String> {
        let config = overlay.config();
        let identity_bytes = identity
            .public_key()
            .try_to_bytes()
            .map_err(|error| format!("the relay identity key is malformed: {error}"))?;
        if identity_bytes != (iroha_crypto::Algorithm::Ed25519, relay_id.as_slice()) {
            return Err("the relay identity key does not match the relay id".to_owned());
        }
        config
            .try_backend_endpoint()
            .map_err(|error| error.to_string())?;
        for (present, name) in [
            (
                overlay.helper_ticket_issuer_public_key().is_some(),
                "vpn.helper_ticket_issuer_public_key_path",
            ),
            (
                overlay.backend_bootstrap_secret().is_some(),
                "vpn.backend_bootstrap_secret_path",
            ),
            (
                config.backend_expected_peer_ids().is_some(),
                "vpn.backend_expected_uid and vpn.backend_expected_gid",
            ),
        ] {
            if !present {
                return Err(format!("{name} is required for paid VPN sessions"));
            }
        }
        let spool: &Path = config
            .receipt_spool_dir
            .as_deref()
            .ok_or("vpn.receipt_spool_dir is required for paid VPN sessions")?;
        let spent_path = absolute_replay_state_path(&config.helper_ticket_replay_store_path)
            .map_err(|error| format!("failed to resolve the replay path: {error}"))?;
        let lease_ms = u64::from(config.lease_secs) * 1_000;
        let spent = load_spent_tickets(
            &spent_path,
            &relay_id,
            config.helper_ticket_replay_store_capacity,
            // A ticket that starts within the clock allowance also ends that much later.
            lease_ms + config.clock_skew_allowance_ms,
            now_ms,
        )?;
        let (store, found) = SessionStore::open(spool, spent, now_ms)?;
        let limits = CreditLimits {
            bytes: config.usage_voucher_credit_window_bytes,
            active_ms: config.usage_voucher_max_age_ms,
            clock_skew_ms: config.clock_skew_allowance_ms,
        };
        let service = Self {
            metrics,
            relay_id,
            identity,
            limits,
            lease_ms,
            store: Arc::new(store),
            sessions: StdMutex::new(HashMap::with_capacity(found.len())),
            claims: StdMutex::new(HashMap::new()),
            admission: Arc::new(Mutex::new(())),
            overlay,
        };
        let recovered = found.len();
        for stored in found {
            let session = Arc::new(PaidSession::new(stored, limits));
            if session.is_over(now_ms) {
                let seat = session
                    .seat_if_free()
                    .expect("a recovered session has no circuit yet");
                service.settle_blocking(&seat)?;
            } else {
                lock(&service.sessions).insert(session.ticket.session_id, session);
            }
        }
        if recovered > 0 {
            info!(
                recovered,
                resumable = lock(&service.sessions).len(),
                "recovered paid VPN sessions"
            );
        }
        Ok(Arc::new(service))
    }

    /// Check everything about a first handshake frame that needs no client hello.
    ///
    /// # Errors
    /// Returns the reason for which the ticket or the request cannot open or resume a session.
    pub(in crate::runtime) async fn verify_open(
        self: &Arc<Self>,
        first_frame: &[u8],
        trust: Option<&Arc<RelayTransportTrust>>,
    ) -> Result<PendingVpnOpen, VpnOpenError> {
        let trust = trust.ok_or(VpnOpenError::NoTrust)?;
        self.verify_open_at(first_frame, trust, unix_time_ms(SystemTime::now()))
            .await
    }

    pub(super) async fn verify_open_at(
        self: &Arc<Self>,
        first_frame: &[u8],
        trust: &Arc<RelayTransportTrust>,
        now_ms: u64,
    ) -> Result<PendingVpnOpen, VpnOpenError> {
        let open = VpnSessionOpenV1::from_frame(first_frame)?;
        let issuer = self
            .overlay
            .helper_ticket_issuer_public_key()
            .ok_or(VpnHelperTicketError::InvalidIssuerPublicKey)?;
        let ticket = VpnHelperTicketV1::parse_at_any_time(&open.ticket, issuer)?;
        if ticket.relay_id != self.relay_id {
            return Err(VpnHelperTicketError::InvalidRelay.into());
        }
        if ticket.expires_at_ms.saturating_sub(ticket.valid_after_ms) > self.lease_ms {
            return Err(VpnOpenError::Lifetime);
        }
        if ticket.expires_at_ms > trust.valid_until_ms {
            return Err(VpnOpenError::OutlivesTrust);
        }
        if ticket.expires_at_ms <= now_ms {
            return Err(VpnHelperTicketError::Expired {
                expires_at_ms: ticket.expires_at_ms,
                now_ms,
            }
            .into());
        }
        if ticket.valid_after_ms > now_ms.saturating_add(self.limits.clock_skew_ms) {
            return Err(VpnOpenError::NotYetValid);
        }
        if let Some(skew) = self.limits.reject_client_time(open.issued_at_ms, now_ms) {
            return Err(skew.into());
        }
        if let Some(session) = self.known_or_unspent(&ticket, now_ms).await? {
            if *session.ticket != ticket || session.is_over(now_ms) {
                return Err(VpnHelperTicketError::Replayed.into());
            }
            if open.attempt <= *session.attempt.borrow() {
                return Err(VpnOpenError::StaleAttempt);
            }
        }
        Ok(PendingVpnOpen {
            service: Arc::clone(self),
            issuer: issuer.clone(),
            trust: Arc::clone(trust),
            open,
            ticket,
            claimed: false,
            displaced: None,
        })
    }

    /// Find the session of a ticket. Without one, the ticket must be unspent.
    async fn known_or_unspent(
        &self,
        ticket: &VpnHelperTicketV1,
        now_ms: u64,
    ) -> Result<Option<Arc<PaidSession>>, VpnOpenError> {
        let find = || lock(&self.sessions).get(&ticket.session_id).cloned();
        if let Some(session) = find() {
            return Ok(Some(session));
        }
        // The ledger of spent tickets may be locked by a write to disk.
        let (store, unspent) = (Arc::clone(&self.store), ticket.clone());
        match blocking(move || store.check_unspent(&unspent, now_ms)).await {
            Err(VpnOpenError::Ticket(VpnHelperTicketError::Replayed)) => {
                // An admission spends the ticket before its session can be found. The client
                // gives a refused ticket up for good, so wait for that admission and look again.
                let _admission = self.admission.lock().await;
                find()
                    .map(Some)
                    .ok_or_else(|| VpnHelperTicketError::Replayed.into())
            }
            unspent => unspent.map(|()| None),
        }
    }

    /// Admit a new session or a newer attempt of a known one. The durable write completes even
    /// when the caller is cancelled. An error before that write leaves the ticket unspent.
    pub(super) async fn commit(
        self: &Arc<Self>,
        pending: &PendingVpnOpen,
    ) -> Result<Arc<PaidSession>, VpnOpenError> {
        let service = Arc::clone(self);
        let stored = StoredSession {
            ticket_frame: Zeroizing::new(pending.open.ticket.clone()),
            ticket_issuer: pending.issuer.clone(),
            ticket: pending.ticket.clone(),
            attempt: pending.open.attempt,
            ledger: LedgerSnapshot::default(),
            closed_at_ms: None,
        };
        tokio::spawn(async move { service.commit_uncancelled(stored).await })
            .await
            .unwrap_or_else(|error| {
                Err(VpnOpenError::Store(format!(
                    "the admission task failed: {error}"
                )))
            })
    }

    async fn commit_uncancelled(
        self: Arc<Self>,
        stored: StoredSession,
    ) -> Result<Arc<PaidSession>, VpnOpenError> {
        let _admission = self.admission.lock().await;
        let now_ms = unix_time_ms(SystemTime::now());
        let known = lock(&self.sessions).get(&stored.ticket.session_id).cloned();
        if let Some(session) = known {
            if *session.ticket != stored.ticket || session.is_over(now_ms) {
                return Err(VpnHelperTicketError::Replayed.into());
            }
            session.save(&self.store, Some(stored.attempt)).await?;
            debug!("resumed a paid VPN session");
            return Ok(session);
        }
        let store = Arc::clone(&self.store);
        let stored = blocking(move || store.admit(&stored, now_ms).map(|()| stored)).await?;
        let session = Arc::new(PaidSession::new(stored, self.limits));
        lock(&self.sessions).insert(session.ticket.session_id, Arc::clone(&session));
        self.metrics.record_vpn_session();
        debug!("admitted a paid VPN session");
        Ok(session)
    }

    /// Settle expired sessions until the relay stops. It never returns.
    pub(in crate::runtime) async fn run_expiry_sweep(self: Arc<Self>) {
        let mut ticks = interval(EXPIRY_SWEEP_INTERVAL);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            self.settle_finished(unix_time_ms(SystemTime::now())).await;
        }
    }

    /// Settle every session that is over and that no circuit is still serving.
    pub(super) async fn settle_finished(self: &Arc<Self>, now_ms: u64) {
        // After an uncertain write only a restart can tell what is on disk.
        if self.store.ensure_healthy().is_err() {
            return;
        }
        let finished: Vec<_> = lock(&self.sessions)
            .values()
            .filter(|session| session.is_over(now_ms))
            .cloned()
            .collect();
        for session in finished {
            if let Some(seat) = session.seat_if_free() {
                self.settle(seat).await;
            }
        }
    }

    /// Close a session for good. Its seat is freed after the last write.
    pub(super) async fn settle(self: &Arc<Self>, seat: Seat) {
        let order = Arc::clone(&seat.session.write_order).lock_owned().await;
        let service = Arc::clone(self);
        let result = blocking(move || {
            let _order = order;
            service.settle_blocking(&seat).map_err(VpnOpenError::Store)
        })
        .await;
        if let Err(error) = result {
            error!(%error, "failed to settle a paid VPN session; a restart recovers its record");
        }
    }

    /// Settle one session. The caller holds its write order. Repeating the call has no effect.
    ///
    /// # Errors
    /// Fails when the durable state is uncertain.
    fn settle_blocking(&self, seat: &Seat) -> Result<(), String> {
        let session = &seat.session;
        let now_ms = unix_time_ms(SystemTime::now());
        let at_ms = {
            let mut phase = lock(&session.phase);
            match *phase {
                Phase::Settled => return Ok(()),
                Phase::Closed { at_ms } => at_ms,
                Phase::Open => {
                    *phase = Phase::Closed { at_ms: now_ms };
                    now_ms
                }
            }
        };
        let stored = session.stored();
        match self.evidence(session, &stored) {
            Ok(evidence) => {
                let artifact = evidence
                    .as_ref()
                    .map(|evidence| VpnSettlementArtifact::new(evidence, at_ms));
                self.store.close(&stored, artifact.as_ref())?;
                info!(
                    settled = artifact.is_some(),
                    "closed a paid VPN session durably"
                );
                if let Some(evidence) = evidence {
                    self.metrics.record_vpn_receipt(&evidence.receipt.receipt);
                }
            }
            // The record is kept for the operator. A retry would fail in the same way.
            Err(error) => error!(
                %error,
                "a paid VPN session has no valid receipt; its record stays in the spool"
            ),
        }
        *lock(&session.phase) = Phase::Settled;
        lock(&self.sessions).remove(&stored.ticket.session_id);
        Ok(())
    }

    /// Signed evidence for the recorded usage. A session without a voucher has none, and its
    /// lease is refunded on the ledger.
    fn evidence(
        &self,
        session: &PaidSession,
        stored: &StoredSession,
    ) -> Result<Option<VpnSettlementEvidence>, String> {
        let receipt = session.meter.ledger().receipt(Instant::now());
        let Some((receipt, voucher)) = receipt.zip(stored.ledger.voucher.clone()) else {
            return Ok(None);
        };
        let receipt = receipt.map_err(|error| error.to_string())?;
        Ok(Some(VpnSettlementEvidence {
            receipt: VpnSignedSessionReceiptV1::try_sign(receipt, self.identity.private_key())
                .map_err(|error| format!("receipt signing failed: {error}"))?,
            voucher,
            lease_id: stored.ticket.lease_id,
        }))
    }

    #[cfg(test)]
    pub(super) fn session(&self, session_id: &[u8; 16]) -> Option<Arc<PaidSession>> {
        lock(&self.sessions).get(session_id).cloned()
    }

    /// Go back into the admission of a session, to the moment when its ticket is spent and the
    /// session cannot be found yet. The returned function completes the admission.
    #[cfg(test)]
    pub(super) async fn reopen_admission_for_test(
        self: &Arc<Self>,
        session_id: [u8; 16],
    ) -> Box<dyn FnOnce()> {
        let admission = Arc::clone(&self.admission).lock_owned().await;
        let service = Arc::clone(self);
        let session = lock(&service.sessions)
            .remove(&session_id)
            .expect("an admitted session");
        Box::new(move || {
            lock(&service.sessions).insert(session_id, session);
            drop(admission);
        })
    }

    /// Save every session after all circuits have finished.
    pub(in crate::runtime) async fn shutdown(self: &Arc<Self>) {
        self.settle_finished(unix_time_ms(SystemTime::now())).await;
        let sessions: Vec<_> = lock(&self.sessions).values().cloned().collect();
        for session in sessions {
            // A session that is closed here failed to settle, and a restart recovers it.
            if session.is_saved() || !session.is_open() {
                continue;
            }
            if let Err(error) = session.save(&self.store, None).await {
                error!(%error, "failed to save a paid VPN session during shutdown");
            }
        }
    }
}

/// A verified request that has not proved possession of its circuit keys yet.
pub(in crate::runtime) struct PendingVpnOpen {
    service: Arc<VpnService>,
    issuer: PublicKey,
    trust: Arc<RelayTransportTrust>,
    open: VpnSessionOpenV1,
    ticket: VpnHelperTicketV1,
    /// Whether this request holds the claim of its session.
    claimed: bool,
    /// Resolves when a newer request takes the claim over.
    displaced: Option<oneshot::Receiver<()>>,
}

impl PendingVpnOpen {
    /// Verify that the payer signed this request for this client hello.
    ///
    /// A session has at most one such circuit that is not attached yet. A newer attempt displaces
    /// an older one and the same attempt is refused, so replaying a captured handshake cannot
    /// occupy more than one circuit.
    ///
    /// # Errors
    /// Returns an error for another signer, another client hello, or an attempt that is not newer.
    pub(in crate::runtime) fn verify_client_hello(
        &mut self,
        client_hello_hash: &[u8; 32],
    ) -> Result<(), VpnOpenError> {
        self.open
            .verify(&self.ticket.metering_public_key, client_hello_hash)?;
        let attempt = self.open.attempt;
        let mut claims = lock(&self.service.claims);
        if claims
            .get(&self.ticket.session_id)
            .is_some_and(|claim| claim.attempt >= attempt)
        {
            return Err(VpnOpenError::StaleAttempt);
        }
        let (sender, displaced) = oneshot::channel();
        claims.insert(
            self.ticket.session_id,
            Claim {
                attempt,
                _displaced: sender,
            },
        );
        self.claimed = true;
        self.displaced = Some(displaced);
        Ok(())
    }

    /// Hash that binds the ticket and the relay's transport trust into the handshake.
    ///
    /// The client hello carries this hash and the signature of the request covers the hello, so
    /// the hash itself cannot cover the request.
    pub(in crate::runtime) fn handshake_binding(&self, descriptor_commit: &[u8]) -> [u8; 32] {
        self.trust
            .vpn_pins(&self.service.relay_id, descriptor_commit)
            .handshake_binding(&self.open.ticket)
    }

    /// Turn the request into its circuit. Nothing is spent yet.
    pub(in crate::runtime) fn into_circuit(self) -> VpnCircuit {
        VpnCircuit {
            service: Arc::clone(&self.service),
            attempt: self.open.attempt,
            pending: Some(self),
            seat: None,
            closed_by_client: false,
        }
    }
}

impl RelayTransportTrust {
    /// The view of this relay that a client must share.
    pub(super) fn vpn_pins<'a>(
        &'a self,
        relay_id: &'a [u8; 32],
        descriptor_commit: &'a [u8],
    ) -> VpnRelayPinsV1<'a> {
        VpnRelayPinsV1 {
            endpoint: &self.quic_multiaddr,
            relay_id,
            mldsa65_public_key: &self.relay_mldsa65_public_key,
            descriptor_commit,
            tls_spki_sha256: &self.tls_spki_sha256,
            certificate_sha256: &self.relay_certificate_sha256,
            directory_snapshot_digest: &self.directory_snapshot_digest,
            tls_server_name: &self.tls_server_name,
            alpn: SORANET_QUIC_ALPN,
        }
    }
}

impl Drop for PendingVpnOpen {
    fn drop(&mut self) {
        if !self.claimed {
            return;
        }
        let mut claims = lock(&self.service.claims);
        if claims
            .get(&self.ticket.session_id)
            .is_some_and(|claim| claim.attempt == self.open.attempt)
        {
            claims.remove(&self.ticket.session_id);
        }
    }
}

/// One circuit of a paid session.
///
/// Await [`Self::finish`] after [`Self::serve`] has returned or was dropped. Without it, dropping
/// the circuit still stops the meter and frees the session, and the next record, the expiry sweep
/// or the shutdown saves the usage.
pub(in crate::runtime) struct VpnCircuit {
    service: Arc<VpnService>,
    pending: Option<PendingVpnOpen>,
    seat: Option<Seat>,
    /// Attempt under which the circuit was admitted.
    attempt: u64,
    closed_by_client: bool,
}

impl VpnCircuit {
    /// Serve the circuit until it ends, and return the reason with which the caller closes the
    /// connection. It never closes the connection itself.
    pub(in crate::runtime) async fn serve(&mut self, io: VpnTunnelIo) -> CircuitEnd {
        let Some(pending) = self.pending.take() else {
            // The caller serves a circuit once.
            return CircuitEnd::ProtocolViolation;
        };
        let closed = connection_closed(&io);
        tokio::select! {
            result = self.serve_pending(pending, io) => {
                let (Ok(end) | Err(end)) = result;
                end
            }
            () = closed => CircuitEnd::StreamEnded,
        }
    }

    async fn serve_pending(
        &mut self,
        mut pending: PendingVpnOpen,
        io: VpnTunnelIo,
    ) -> Result<CircuitEnd, CircuitEnd> {
        let session_id = pending.ticket.session_id;
        let adapter = VpnAdapter::new(
            VpnSession::from_parts(Arc::clone(&self.service.metrics)),
            Arc::clone(&self.service.overlay),
        );
        // Until the attach cell arrives the client has proved nothing about this circuit: the
        // frames before it could be a recording.
        let displaced = pending.displaced.take().ok_or(CircuitEnd::NotAttached)?;
        let attach = timeout(
            HANDSHAKE_STREAM_TIMEOUT,
            attach(io, adapter.clone(), session_id),
        );
        let (mut writer, mut client) = tokio::select! {
            attached = attach => match attached {
                Ok(Ok(attached)) => attached,
                Ok(Err(error)) => {
                    warn!(%error, "vpn circuit was not attached");
                    return Err(CircuitEnd::NotAttached);
                }
                Err(_) => {
                    warn!("timed out waiting for the vpn attach cell");
                    return Err(CircuitEnd::NotAttached);
                }
            },
            _ = displaced => return Err(CircuitEnd::Superseded),
        };
        let attempt = pending.open.attempt;
        let session = self.service.commit(&pending).await.map_err(|error| {
            warn!(%error, "vpn session admission failed");
            error.circuit_end()
        })?;
        drop(pending);

        let now_ms = unix_time_ms(SystemTime::now());
        let remaining = Duration::from_millis(session.ticket.expires_at_ms.saturating_sub(now_ms));
        let mut newest = session.attempt.subscribe();
        let end = tokio::select! {
            biased;
            _ = newest.wait_for(|newest| *newest > attempt) => {
                // The old connection is usually dead, so its stream is not finished.
                return Ok(CircuitEnd::Superseded);
            }
            () = sleep(remaining) => CircuitEnd::Expired,
            end = self.serve_session(&session, &mut writer, &mut client, adapter) => {
                let (Ok(end) | Err(end)) = end;
                end
            }
        };
        // A newer circuit of the session must not wait for a client that no longer answers here.
        tokio::select! {
            () = writer.finish(HANDSHAKE_STREAM_TIMEOUT) => {}
            _ = newest.wait_for(|newest| *newest > attempt) => {}
        }
        Ok(end)
    }

    async fn serve_session(
        &mut self,
        session: &Arc<PaidSession>,
        writer: &mut TunnelWriter,
        client: &mut ClientReader<super::stream::TunnelReader>,
        adapter: VpnAdapter,
    ) -> Result<CircuitEnd, CircuitEnd> {
        let refuse = |end: CircuitEnd, error: &dyn fmt::Display| {
            warn!(%error, %end, "vpn circuit ended");
            end
        };
        let seat = session.seat_to_serve().await;
        self.seat = Some(seat.map_err(|error| refuse(error.circuit_end(), &error))?);
        let service = Arc::clone(&self.service);
        let config = service.overlay.config();
        let mut cells = VpnBridge::new(adapter, client.circuit_id, client.flow_label)
            .map_err(|error| refuse(CircuitEnd::ProtocolViolation, &error))?;
        let terms = session.meter.ledger().terms(Instant::now());
        cells
            .send_control(writer, terms.to_control_payload())
            .await
            .map_err(|error| refuse(CircuitEnd::StreamEnded, &error))?;
        let setup_limit = Duration::from_millis(config.usage_voucher_setup_timeout_ms);
        match timeout(setup_limit, client.first_voucher(&session.meter)).await {
            Ok(Ok(None)) => {}
            Ok(Ok(Some(end))) => return Ok(self.end(end)),
            Ok(Err(error)) => return Err(refuse(close_reason(&error), &error)),
            Err(elapsed) => return Err(refuse(CircuitEnd::VoucherRefused, &elapsed)),
        }
        // The caller also ends this wait at ticket expiry and when the connection closes.
        let backend = timeout(BACKEND_START_LIMIT, service.start_backend(session))
            .await
            .map_err(|elapsed| refuse(CircuitEnd::BackendUnavailable, &elapsed))?
            .map_err(|error| refuse(CircuitEnd::BackendUnavailable, &error))?;

        let _running = session.meter.start();
        let credit_wait = Duration::from_millis(config.usage_voucher_max_age_ms);
        let idle_cover = config.cover.enabled.then(|| IdleCover {
            interval: Duration::from_millis(u64::from(config.cover.heartbeat_ms)),
            max_jitter: Duration::from_millis(u64::from(config.cover.max_jitter_millis)),
        });
        let served = bridge::run(
            client,
            writer,
            &mut cells,
            backend,
            &session.meter,
            credit_wait,
            idle_cover,
        );
        tokio::select! {
            end = served => match end {
                Ok(end) => Ok(self.end(end)),
                Err(error) => Err(refuse(close_reason(&error), &error)),
            },
            error = service.keep_saved(session) => {
                Err(refuse(error.circuit_end(), &error))
            }
        }
    }

    fn end(&mut self, end: End) -> CircuitEnd {
        self.closed_by_client = end == End::ClientClosed;
        match end {
            End::ClientClosed => CircuitEnd::Closed,
            End::ClientGone => CircuitEnd::StreamEnded,
            End::BackendClosed => CircuitEnd::BackendUnavailable,
            End::CreditExhausted => CircuitEnd::CreditExhausted,
        }
    }

    /// Save the usage of the circuit and free its session. A session that the client closed or
    /// whose ticket expired is settled. Repeating the call has no effect.
    ///
    /// Returns `false` when the time for the records of a circuit is over before the write is. The
    /// write itself continues.
    pub(in crate::runtime) async fn finish(&mut self) -> bool {
        let Some(seat) = self.seat.take() else {
            return true;
        };
        seat.session.meter.stop();
        let service = Arc::clone(&self.service);
        let (attempt, closed_by_client) = (self.attempt, self.closed_by_client);
        // The task owns the seat, so a slow disk also delays the next circuit of the session.
        let work = tokio::spawn(async move {
            let session = &seat.session;
            let superseded = *session.attempt.borrow() > attempt;
            let now_ms = unix_time_ms(SystemTime::now());
            if session.is_over(now_ms) || (closed_by_client && !superseded) {
                service.settle(seat).await;
            } else if let Err(error) = session.save(&service.store, None).await {
                error!(%error, "failed to save the usage of a paid VPN session");
            }
        });
        let saved = timeout(RECORDS_DEADLINE, work).await.is_ok();
        if !saved {
            warn!("saving a paid VPN session is slow and continues in the background");
        }
        saved
    }
}

impl Drop for VpnCircuit {
    fn drop(&mut self) {
        if let Some(seat) = &self.seat {
            seat.session.meter.stop();
        }
    }
}

impl VpnService {
    async fn start_backend(
        &self,
        session: &PaidSession,
    ) -> Result<backend::BackendStream, backend::BackendError> {
        let config = self.overlay.config();
        let missing = || backend::BackendError::Refused("the backend is not configured".to_owned());
        let endpoint = config.try_backend_endpoint()?;
        let (uid, gid) = config.backend_expected_peer_ids().ok_or_else(missing)?;
        let secret = self
            .overlay
            .backend_bootstrap_secret()
            .ok_or_else(missing)?;
        let mut stream = backend::connect(endpoint.path(), uid, gid).await?;
        backend::start_session(&mut stream, &session.ticket, secret).await?;
        Ok(stream)
    }

    /// Record the usage of a served session at every interval. Returns only on failure.
    pub(super) async fn keep_saved(&self, session: &Arc<PaidSession>) -> VpnOpenError {
        let mut ticks = interval(CHECKPOINT_INTERVAL);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        ticks.tick().await;
        loop {
            ticks.tick().await;
            if let Err(error) = self.store.ensure_healthy() {
                return VpnOpenError::Store(error);
            }
            if !session.is_open() {
                return VpnHelperTicketError::Replayed.into();
            }
            if !session.is_saved()
                && let Err(error) = session.save(&self.store, None).await
            {
                return error;
            }
        }
    }
}

/// Open the tunnel stream and read the cell that proves possession of the circuit keys.
async fn attach(
    io: VpnTunnelIo,
    adapter: VpnAdapter,
    session_id: [u8; 16],
) -> Result<(TunnelWriter, ClientReader<super::stream::TunnelReader>), AttachError> {
    let (writer, reader) = io.open().await?;
    let mut client = ClientReader {
        stream: reader,
        adapter,
        circuit_id: session_id,
        flow_label: VpnFlowLabelV1::for_session(&session_id),
    };
    match client
        .next(|cell| matches!(cell, ClientCell::Attach))
        .await?
    {
        Some(true) => Ok((writer, client)),
        Some(false) => Err(BridgeError::from(ProtocolError("the first cell must attach")).into()),
        None => {
            Err(BridgeError::from(ProtocolError("the stream ended before it was attached")).into())
        }
    }
}

#[derive(Debug, Error)]
enum AttachError {
    #[error(transparent)]
    Open(#[from] super::stream::OpenStreamError),
    #[error(transparent)]
    Cell(#[from] BridgeError),
}

const fn close_reason(error: &BridgeError) -> CircuitEnd {
    match error {
        BridgeError::Tunnel(_) => CircuitEnd::StreamEnded,
        BridgeError::Backend(_) => CircuitEnd::BackendUnavailable,
        BridgeError::Protocol(_) | BridgeError::Framing(_) => CircuitEnd::ProtocolViolation,
        BridgeError::Voucher(_) => CircuitEnd::VoucherRefused,
    }
}

fn connection_closed(io: &VpnTunnelIo) -> impl Future<Output = ()> + use<> {
    let connection = match io {
        VpnTunnelIo::Ordinary { connection, .. } => Some(connection.clone()),
        // The lane itself reports the end of a strict circuit.
        VpnTunnelIo::Strict(_) => None,
    };
    async move {
        match connection {
            Some(connection) => {
                connection.closed().await;
            }
            None => std::future::pending().await,
        }
    }
}
