//! One admitted circuit, from its first stream to its last record.
//!
//! [`LiveCircuit`] owns everything that belongs to the circuit, and it ends in one order:
//!
//! 1. The connection closes, or the relay closes it.
//! 2. The work of the circuit ends. Work that does not notice the close is cancelled.
//! 3. The VPN session completes its records.
//! 4. The circuit gives back its [`Place`] in the relay and records its end.
//!
//! A circuit that is cancelled on the way, or that panics, still goes through step 4.
use super::{
    cover::Cover,
    shutdown::{OwnedTask, ShutdownSignal, WORK_DEADLINE},
    *,
};
use crate::circuit::CircuitRegistration;

/// How a circuit carries its streams.
pub(super) enum Transport {
    /// QUIC streams next to best-effort cover.
    Streams(Cover),
    /// Lanes inside cells that leave on a strict schedule.
    Strict(ConstantRateProfileSpec),
    /// Strict lanes whose cells a test sends itself.
    #[cfg(test)]
    Lanes(StrictMuxTransport),
}

/// The paid session of a circuit. The task that serves it holds the lock until it ends.
pub(super) type SharedVpnCircuit = Arc<Mutex<VpnCircuit>>;

/// Why a circuit ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum End {
    Connection(quinn::ConnectionError),
    /// The relay stops.
    Shutdown,
    /// The strict schedule could not start.
    TransportUnavailable,
    /// A task of the circuit panicked.
    TaskFailed,
}
impl End {
    /// Stable code for the compliance log. A client chooses the text of its own close, so that
    /// text never reaches a log.
    const fn reason(&self) -> &'static str {
        use quinn::ConnectionError as Error;
        match self {
            Self::Connection(Error::ApplicationClosed(_) | Error::ConnectionClosed(_)) => {
                "closed_by_client"
            }
            Self::Connection(Error::LocallyClosed) => "closed_by_relay",
            Self::Connection(Error::TimedOut) => "timed_out",
            Self::Connection(Error::Reset) => "reset",
            Self::Connection(_) => "transport_error",
            Self::Shutdown => "relay_shutdown",
            Self::TransportUnavailable => "transport_unavailable",
            Self::TaskFailed => "task_failed",
        }
    }
    /// What the relay tells the client. The first close of a connection wins.
    const fn close(&self) -> Option<(u32, &'static [u8])> {
        match self {
            Self::Connection(_) => None,
            Self::Shutdown => Some((0, admission::STOPPING)),
            Self::TransportUnavailable => Some((
                STRICT_CONSTANT_RATE_CLOSE_CODE,
                b"strict constant-rate transport unavailable",
            )),
            Self::TaskFailed => Some((0, b"circuit failure")),
        }
    }
}

/// The place of one circuit in the relay: its registry entry and its congestion slot.
///
/// Dropping it gives both back and records the end of the circuit.
pub(super) struct Place {
    registration: Option<CircuitRegistration>,
    lease: Option<CongestionLease>,
    remote: SocketAddr,
    resources: MonitorCircuitResources,
    pub(super) ended: &'static str,
    /// The circuit ends for the client before its records are complete.
    ended_at: Option<Instant>,
}
impl Place {
    pub(super) fn new(
        registration: CircuitRegistration,
        lease: Option<CongestionLease>,
        remote: SocketAddr,
        resources: MonitorCircuitResources,
    ) -> Self {
        Self {
            registration: Some(registration),
            lease,
            remote,
            resources,
            ended: "cancelled",
            ended_at: None,
        }
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        let Some(registration) = self.registration.take() else {
            return;
        };
        let id = registration.id();
        let state = registration.close();
        drop(self.lease.take());
        let resources = &self.resources;
        let active = resources.registry.active_len() as u64;
        let now = SystemTime::now();
        resources.privacy.record_active_sample(now, active);
        resources
            .privacy_events
            .record_active_sample(resources.mode.into(), now, active);
        let Some(log) = resources.compliance.as_ref() else {
            return;
        };
        let ended_at = self.ended_at.unwrap_or_else(Instant::now);
        let lifetime = state.as_ref().map(|state| {
            let lifetime = ended_at.saturating_duration_since(state.opened_at);
            u64::try_from(lifetime.as_millis()).unwrap_or(u64::MAX)
        });
        let kem = state.as_ref().map(|state| state.kem.to_string());
        let signatures = state.as_ref().map(|state| {
            state
                .signatures
                .iter()
                .map(|signature| (signature.id.to_string(), signature.required))
                .collect::<Vec<_>>()
        });
        if let Err(error) = log.log_circuit_closed(
            self.remote,
            resources.mode,
            id,
            lifetime,
            kem.as_deref(),
            signatures.as_deref(),
            state.as_ref().map(|state| state.padding),
            active,
            self.ended,
        ) {
            warn!(%error, "failed to write compliance log entry");
        }
    }
}

/// A circuit that the relay has accepted and that nothing has used yet.
pub(super) struct LiveCircuit {
    pub(super) connection: Connection,
    pub(super) transport: Transport,
    pub(super) record_layer: Arc<RecordLayer>,
    pub(super) vpn: Option<VpnCircuit>,
    pub(super) place: Place,
}
impl LiveCircuit {
    /// Serve the circuit until its connection ends or the relay stops.
    pub(super) async fn serve(self, signal: ShutdownSignal) {
        let Self {
            connection,
            transport,
            record_layer,
            vpn,
            mut place,
        } = self;
        // The session outlives the task that serves it, so it completes its records even when that
        // task is cancelled.
        let vpn = vpn.map(|circuit| Arc::new(Mutex::new(circuit)));
        let mut work = JoinSet::new();
        let started = start(
            &connection,
            transport,
            record_layer,
            vpn.clone(),
            &place,
            &signal,
            &mut work,
        );
        let (pacing, end) = match started {
            Ok(pacing) => {
                let tunnel = vpn.is_some();
                (pacing, ended(&connection, &mut work, tunnel, &signal).await)
            }
            Err(error) => {
                warn!(%error, "strict constant-rate transport failed during circuit setup");
                place.resources.metrics.record_failure();
                (None, End::TransportUnavailable)
            }
        };
        place.ended = end.reason();
        place.ended_at = Some(Instant::now());
        if let Some((code, reason)) = end.close() {
            connection.close(code.into(), reason);
        }
        drop(pacing);
        join(work).await;
        if let Some(vpn) = vpn
            && !vpn.lock().await.finish().await
        {
            let lifecycle = place.resources.metrics.lifecycle();
            lifecycle.record_unfinished_circuits(1);
        }
        debug!(reason = place.ended, "SoraNet circuit ended");
    }
}

/// Start the work of a circuit, and the task that paces it.
fn start(
    connection: &Connection,
    transport: Transport,
    record_layer: Arc<RecordLayer>,
    vpn: Option<SharedVpnCircuit>,
    place: &Place,
    signal: &ShutdownSignal,
    work: &mut JoinSet<()>,
) -> Result<Option<OwnedTask>, StrictConstantRateRuntimeError> {
    let resources = &place.resources;
    let remote = place.remote;
    let exit = ExitStreamResources {
        kaigi: resources.kaigi.clone(),
        privacy: Arc::clone(&resources.privacy),
        privacy_events: Arc::clone(&resources.privacy_events),
        privacy_mode: resources.mode.into(),
        mode: resources.mode,
        compliance: resources.compliance.clone(),
    };
    let (pacing, lanes) = match transport {
        Transport::Streams(cover) => {
            preauth::grant_application_credit(connection);
            let task = cover.spawn(connection.clone(), Arc::clone(&resources.metrics));
            (task.map(OwnedTask::new), None)
        }
        Transport::Strict(profile) => {
            let (task, lanes) = spawn_strict_constant_rate_transport(
                connection.clone(),
                profile,
                Arc::clone(&resources.metrics),
                &record_layer,
            )?;
            (Some(OwnedTask::new(task)), Some(lanes))
        }
        #[cfg(test)]
        Transport::Lanes(lanes) => (None, Some(lanes)),
    };
    if let Some(lanes) = lanes {
        work.spawn(RelayRuntime::serve_strict_mux(
            lanes,
            connection.clone(),
            resources.clone(),
            exit,
            remote,
            vpn,
        ));
        return Ok(pacing);
    }
    work.spawn(RelayRuntime::ingest_measurement_streams(
        connection.clone(),
        resources.clone(),
        remote,
        Arc::clone(&record_layer),
        signal.clone(),
    ));
    let connection = connection.clone();
    if let Some(vpn) = vpn {
        work.spawn(async move {
            let io = VpnTunnelIo::Ordinary {
                connection: connection.clone(),
                record_layer,
            };
            let end = vpn.lock().await.serve(io).await;
            // The circuit exists for this tunnel only.
            connection.close(0u32.into(), end.reason().as_bytes());
        });
    } else {
        let signal = signal.clone();
        work.spawn(RelayRuntime::serve_exit_streams(
            connection,
            exit,
            remote,
            record_layer,
            signal,
        ));
    }
    Ok(pacing)
}

/// Wait for the end of a circuit.
///
/// When the relay stops, the circuit completes the streams that it serves. It then ends at once,
/// so idle circuits do not hold up the relay. A tunnel can run for hours and has nothing to
/// complete, so it ends at once as well.
async fn ended(
    connection: &Connection,
    work: &mut JoinSet<()>,
    tunnel: bool,
    signal: &ShutdownSignal,
) -> End {
    loop {
        tokio::select! {
            biased;
            error = connection.closed() => return End::Connection(error),
            () = signal.closing() => return End::Shutdown,
            Some(ended) = work.join_next() => {
                if ended.is_err_and(|error| error.is_panic()) {
                    warn!("circuit work panicked");
                    return End::TaskFailed;
                }
            }
            () = signal.draining(), if tunnel || work.is_empty() => return End::Shutdown,
        }
    }
}

/// Wait for work whose connection has closed, and cancel what does not end by itself.
async fn join(mut work: JoinSet<()>) {
    let stopped = timeout(WORK_DEADLINE, async {
        while work.join_next().await.is_some() {}
    })
    .await;
    if stopped.is_err() {
        warn!("cancelling circuit work that did not end with its connection");
        work.shutdown().await;
    }
}

#[cfg(test)]
pub(super) mod tests;
