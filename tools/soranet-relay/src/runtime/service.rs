//! The relay as a whole: what it starts, how long it serves, and the order in which it ends.
//!
//! An orderly end loses no record. It goes through these steps, each with a time limit:
//!
//! 1. New connections are refused, and the circuits drain (see [`super::shutdown`]).
//! 2. The paid VPN sessions are saved.
//! 3. The uptime of the running epoch is recorded.
//! 4. The endpoint tells its last peers that it is gone.
//! 5. The compliance log completes what the steps above have written.
//!
//! The admin listener ends last, so the metrics of a drain remain visible. The private-read service
//! drains at the same time as the circuits.
use crate::private_read::{self, PrivateReads};

use super::{
    shutdown::{Circuits, DrainReport, ShutdownSignal, Worker},
    uptime::track_uptime,
    *,
};
use std::{convert::Infallible, future::Future};

/// Time to record the uptime of the running epoch.
const UPTIME_DEADLINE: Duration = Duration::from_secs(5);
/// Time to save the paid VPN sessions that no circuit has saved.
const SETTLEMENT_DEADLINE: Duration = Duration::from_secs(10);
/// Time to tell the last peers that the endpoint is gone.
const FAREWELL_DEADLINE: Duration = Duration::from_secs(3);
/// Time that the compliance log has for its last records.
const FLUSH_DEADLINE: Duration = Duration::from_secs(5);

impl RelayRuntime {
    fn bind_quic(&self, address: SocketAddr) -> Result<Endpoint, RelayError> {
        crate::udp_socket::listen(self.server_config.clone(), address)
            .map_err(|error| RelayError::Quic(error.to_string()))
    }

    /// Start the relay control/data planes until shutdown is requested.
    ///
    /// # Errors
    /// Reports a listener that cannot be opened, and a part of the relay that ended although
    /// nothing asked it to. The relay has completed its records then as well.
    pub async fn run(self) -> Result<(), RelayError> {
        // Reject before constructing the endpoint so unqualified Quinn cannot
        // bind a socket or receive unauthenticated traffic.
        validate_shipping_quinn_dependency()?;
        let listen_addr = self.config.listen_addr()?;
        let admin = self.bind_admin().await?;
        let reads = private_read::start(&self.config, Arc::clone(self.metrics.private_read()))?;
        let endpoint = self.bind_quic(listen_addr)?;
        let listen = endpoint
            .local_addr()
            .map_err(|error| RelayError::Quic(error.to_string()))?;
        info!(
            mode = self.config.mode.as_label(),
            %listen,
            "relay listening for SoraNet connections"
        );
        self.serve_with_reads(endpoint, admin, reads, shutdown_signal())
            .await
    }

    /// Exercise the production QUIC listener on an ephemeral IPv4 loopback socket.
    ///
    /// Only the isolated Kaigi qualification worker uses this entry point. It has no
    /// admin, VPN or private-read listener, and every hub must be on loopback too.
    ///
    /// # Errors
    /// Refuses a non-local configuration, an invalid identity, or a failed listener.
    #[cfg(any(test, all(feature = "loopback-testing", feature = "dev-tools")))]
    pub async fn run_kaigi_loopback(
        config: RelayConfig,
        strict: bool,
        ready: impl FnOnce(SocketAddr) -> io::Result<()>,
    ) -> Result<(), RelayError> {
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        let hubs = config
            .exit_routing
            .kaigi_stream
            .as_ref()
            .map(|route| &route.hubs);
        if config.listen_addr()? != address
            || config.mode != RelayMode::Exit
            || config.admin_listen.is_some()
            || config.vpn.is_some()
            || config.private_read.is_some()
            || (strict
                && (config.constant_rate_capability().is_some()
                    || config.constant_rate_profile()
                        != crate::constant_rate::ConstantRateProfileName::Core))
            || !hubs.is_some_and(|hubs| {
                !hubs.is_empty()
                    && hubs
                        .iter()
                        .all(|hub| hub.trust_anchor_path.is_some() && local_kaigi_hub(&hub.ws_url))
            })
        {
            return Err(ConfigError::Routing(
                "Kaigi qualification needs 127.0.0.1:0 and only local, pinned Kaigi hubs".into(),
            )
            .into());
        }
        let mut relay = Self::new(config)?;
        let mut context = relay.circuit_context();
        if strict {
            // This context is constructed only here, for this fixed local endpoint. The
            // shipping configuration, preflight and runtime constructor never enable it.
            relay
                .server_config
                .transport_config(Self::quic_transport_config(true));
            Arc::make_mut(&mut context.server_caps).constant_rate =
                Some(capability::ConstantRateCapability {
                    version: 1,
                    mode: ConstantRateMode::Strict,
                    cell_bytes: CONSTANT_RATE_CELL_BYTES as u16,
                });
            context.strict_kaigi_loopback = true;
        }
        let endpoint = relay.bind_quic(address)?;
        // Register SIGTERM before announcing readiness, even for an immediate stop.
        let stop = shutdown_signal();
        tokio::pin!(stop);
        let early = std::future::poll_fn(|cx| std::task::Poll::Ready(stop.as_mut().poll(cx))).await;
        if let std::task::Poll::Ready(result) = early {
            return result.map_err(RelayError::Io);
        }
        ready(endpoint.local_addr()?)?;
        relay.serve_context(endpoint, None, stop, context).await
    }

    /// Serve circuits next to the private-read service. If one of them ends, so does the other.
    async fn serve_with_reads(
        &self,
        endpoint: Endpoint,
        admin: Option<TcpListener>,
        mut reads: Option<PrivateReads>,
        stop: impl Future<Output = io::Result<()>>,
    ) -> Result<(), RelayError> {
        let stop = async {
            let stopped = tokio::select! {
                stopped = stop => stopped,
                () = private_read::ended(&mut reads) => {
                    Err(io::Error::other("the private-read service ended unexpectedly"))
                }
            };
            if let Some(reads) = &reads {
                reads.start_drain();
            }
            stopped
        };
        let served = self.serve(endpoint, admin, stop).await;
        if let Some(reads) = reads {
            reads.stop().await;
        }
        served
    }

    /// Open the admin listener of the configuration.
    ///
    /// Without it the relay would run where its operator cannot see it, so a failure is fatal.
    pub(super) async fn bind_admin(&self) -> Result<Option<TcpListener>, RelayError> {
        let Some(address) = self.config.admin_addr()? else {
            return Ok(None);
        };
        let listener = TcpListener::bind(address).await.map_err(|error| {
            RelayError::Io(io::Error::new(
                error.kind(),
                format!("failed to open the admin listener on {address}: {error}"),
            ))
        })?;
        info!(listen = %listener.local_addr()?, "authenticated admin server listening");
        Ok(Some(listener))
    }

    /// Serve circuits until `stop` completes, then end in order.
    pub(super) async fn serve(
        &self,
        endpoint: Endpoint,
        admin: Option<TcpListener>,
        stop: impl Future<Output = io::Result<()>>,
    ) -> Result<(), RelayError> {
        self.serve_context(endpoint, admin, stop, self.circuit_context())
            .await
    }

    async fn serve_context(
        &self,
        endpoint: Endpoint,
        admin: Option<TcpListener>,
        stop: impl Future<Output = io::Result<()>>,
        context: CircuitContext,
    ) -> Result<(), RelayError> {
        let mut circuits = Circuits::new();
        let signal = circuits.signal();
        let mut uptime = Worker::spawn(
            "uptime",
            track_uptime(
                Arc::clone(&self.performance),
                self.relay_id,
                self.incentives.clone(),
                signal.clone(),
            ),
        );
        let mut admin = admin.map(|listener| {
            let resources = AdminResources {
                metrics: Arc::clone(&self.metrics),
                privacy: Arc::clone(&self.privacy),
                privacy_events: Arc::clone(&self.privacy_events),
                proxy_policy_events: Arc::clone(&self.proxy_policy_events),
                performance: Arc::clone(&self.performance),
            };
            let authorization = self
                .admin_authorization
                .clone()
                .expect("validated admin listener has authentication");
            let (relay_id, mode) = (self.relay_id, self.config.mode);
            Worker::spawn(
                "admin",
                Self::serve_admin(resources, relay_id, listener, mode, authorization),
            )
        });

        let mut settlement = self
            .vpn
            .clone()
            .map(|vpn| Worker::spawn("vpn settlement", vpn.run_expiry_sweep()));

        let pending = preauth::PendingHandshakes::new(
            self.config.congestion_config().max_circuits_per_client,
        );
        let ended = {
            tokio::pin!(stop);
            loop {
                tokio::select! {
                    incoming = endpoint.accept() => match incoming {
                        Some(incoming) => {
                            Self::accept(incoming, &context, &pending, &mut circuits, &signal);
                        }
                        None => break Err(RelayError::Quic("the endpoint has closed".to_owned())),
                    },
                    () = circuits.reap() => {}
                    stopped = &mut stop => break stopped.map_err(RelayError::Io),
                    worker = uptime.ended() => break Err(worker_ended(worker)),
                    worker = end_of(admin.as_mut()) => break Err(worker_ended(worker)),
                    worker = end_of(settlement.as_mut()) => break Err(worker_ended(worker)),
                }
            }
        };
        match &ended {
            Ok(()) => info!("shutdown requested; draining circuits"),
            Err(error) => warn!(%error, "relay stops; draining circuits"),
        }
        self.end(&endpoint, circuits, uptime, settlement).await;
        if let Some(admin) = admin {
            admin.cancel().await;
        }
        ended
    }

    /// Give a validated connection attempt a task of its own.
    fn accept(
        incoming: Incoming,
        context: &CircuitContext,
        pending: &Arc<preauth::PendingHandshakes>,
        circuits: &mut Circuits,
        signal: &ShutdownSignal,
    ) {
        let Some(incoming) = Self::require_validated_quic_address(incoming) else {
            return;
        };
        let Some(pending) = pending.acquire(incoming.remote_address()) else {
            context.metrics.record_capacity_reject();
            incoming.refuse();
            return;
        };
        circuits.spawn(Self::handle_incoming(
            incoming,
            context.clone(),
            pending,
            signal.clone(),
        ));
    }

    async fn end(
        &self,
        endpoint: &Endpoint,
        circuits: Circuits,
        uptime: Worker,
        settlement: Option<Worker>,
    ) {
        let drain = circuits.drain(self.config.shutdown_config().drain_timeout());
        let report = tokio::select! {
            report = drain => report,
            never = refuse_connections(endpoint) => match never {},
        };
        let DrainReport {
            open,
            late,
            abandoned,
        } = report;
        let lifecycle = self.metrics.lifecycle();
        lifecycle.record_late_circuits(late);
        lifecycle.record_unfinished_circuits(abandoned);
        if late > 0 || abandoned > 0 {
            warn!(
                open,
                late,
                abandoned,
                "circuits did not end within shutdown.drain_timeout_millis; abandoned circuits \
                 have not written their last records"
            );
        } else {
            info!(open, "circuits drained");
        }
        if let Some(settlement) = settlement {
            settlement.cancel().await;
        }
        if let Some(vpn) = self.vpn.as_ref()
            && timeout(SETTLEMENT_DEADLINE, vpn.shutdown()).await.is_err()
        {
            warn!(
                "paid VPN sessions were not saved in time; a restart recovers their last records"
            );
        }
        uptime.finish(UPTIME_DEADLINE).await;
        endpoint.close(0u32.into(), admission::STOPPING);
        let _ = timeout(FAREWELL_DEADLINE, endpoint.wait_idle()).await;
        if let Some(log) = self.compliance.as_ref() {
            let unconfirmed = log.flush(FLUSH_DEADLINE).await;
            if unconfirmed > 0 {
                warn!(
                    unconfirmed,
                    "the disk did not confirm the last compliance records in time"
                );
            }
        }
    }
}

#[cfg(any(test, all(feature = "loopback-testing", feature = "dev-tools")))]
fn local_kaigi_hub(url: &str) -> bool {
    use tokio_tungstenite::tungstenite::http::Uri;
    url.parse::<Uri>().is_ok_and(|uri| {
        uri.scheme_str() == Some("wss")
            && uri.host() == Some("127.0.0.1")
            && uri.port_u16().is_some_and(|port| port != 0)
    })
}

/// Wait for the operator, or for the supervisor of the process, to stop the relay.
#[cfg(unix)]
async fn shutdown_signal() -> io::Result<()> {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        received = terminate.recv() => received.ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "SIGTERM signal stream ended")
        }),
    }
}

/// Wait for the operator to stop the relay.
#[cfg(not(unix))]
async fn shutdown_signal() -> io::Result<()> {
    tokio::signal::ctrl_c().await
}

/// Refuse those who dial while the relay drains, so that they turn to another relay at once.
async fn refuse_connections(endpoint: &Endpoint) -> Infallible {
    while let Some(incoming) = endpoint.accept().await {
        incoming.refuse();
    }
    std::future::pending().await
}

async fn end_of(worker: Option<&mut Worker>) -> &'static str {
    match worker {
        Some(worker) => worker.ended().await,
        None => std::future::pending().await,
    }
}

fn worker_ended(name: &'static str) -> RelayError {
    RelayError::Io(io::Error::other(format!(
        "the {name} task ended unexpectedly"
    )))
}

#[cfg(test)]
mod tests;
