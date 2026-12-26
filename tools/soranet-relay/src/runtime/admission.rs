//! From a validated QUIC address to an admitted circuit.
//!
//! An attempt passes these gates in this order:
//!
//! 1. The abuse controls charge the source address, before TLS.
//! 2. The congestion control reserves a place.
//! 3. The client completes the handshake and proves its credential.
//! 4. The registry admits the circuit.
//! 5. The compliance log holds the record of the circuit.
//!
//! Only then does the attempt count as a success, and only then does the circuit take work. A gate
//! that refuses gives back what the earlier ones reserved. A relay that stops leaves the first
//! three gates at once. It never cancels the later ones.
use super::{
    live_circuit::{LiveCircuit, Place, Transport},
    shutdown::ShutdownSignal,
    *,
};
use crate::{
    congestion::Reservation,
    dos::{AttemptContext, Throttle},
};

/// What a client reads when the relay stops.
pub(super) const STOPPING: &[u8] = b"relay shutting down";
/// What a client reads after a handshake that failed for any reason but a downgrade.
const HANDSHAKE_FAILURE: &[u8] = b"handshake failure";

/// A client that the relay turns away because of a limit, and not because of what it sent.
struct Refusal {
    scope: ThrottleScope,
    category: &'static str,
    /// For the operator.
    reason: String,
    audit: Option<ThrottleAudit>,
    /// For the client.
    close: &'static [u8],
}
impl Refusal {
    fn capacity(category: &'static str, reason: String, close: &'static [u8]) -> Self {
        Self {
            scope: ThrottleScope::Congestion,
            category,
            reason,
            audit: None,
            close,
        }
    }

    fn abuse(throttle: Throttle, dos: &DoSControls) -> Self {
        let mut audit = ThrottleAudit {
            scope: "emergency_consensus",
            cooldown: Some(throttle.cooldown),
            window: None,
            burst_limit: None,
            max_entries: None,
            observed_gap: None,
        };
        let (scope, category) = match throttle.reason {
            ThrottleReason::Emergency => (ThrottleScope::Emergency, "throttle.emergency"),
            ThrottleReason::RemoteQuota => {
                let limits = dos.remote_quota_limits();
                audit.scope = "per_remote";
                audit.window = Some(limits.window());
                audit.burst_limit = Some(limits.burst());
                audit.max_entries = Some(limits.max_entries());
                (ThrottleScope::RemoteQuota, "throttle.remote_quota")
            }
        };
        let cooldown = throttle.cooldown.as_secs();
        Self {
            scope,
            category,
            reason: format!("dos throttle ({}, cooldown {cooldown}s)", throttle.reason),
            audit: Some(audit),
            close: b"throttled",
        }
    }

    /// Account for the refusal.
    fn record(&self, context: &CircuitContext, remote: SocketAddr) {
        let now = SystemTime::now();
        let CircuitContext {
            metrics,
            privacy,
            privacy_events,
            ..
        } = context;
        match self.scope {
            ThrottleScope::Congestion => {
                metrics.record_capacity_reject();
                privacy.record_capacity_reject(now);
            }
            ThrottleScope::Cooldown => {
                metrics.record_throttled();
                metrics.record_handshake_cooldown_throttle();
            }
            ThrottleScope::RemoteQuota => {
                metrics.record_throttled();
                metrics.record_remote_quota_throttle();
            }
            // The abuse controls have already counted the emergency itself.
            ThrottleScope::Emergency => metrics.record_throttled(),
        }
        privacy.record_throttle(now, self.scope);
        privacy.record_gar_category(now, self.category);
        // The aggregate shows the cooldowns that the relay imposes on a source. The pace of
        // handshakes is a constant of its configuration.
        if self.scope != ThrottleScope::Cooldown
            && let Some(cooldown) = self.audit.and_then(|audit| audit.cooldown)
        {
            privacy.record_throttle_cooldown(now, cooldown);
        }
        let mode: SoranetPrivacyModeV1 = context.mode.into();
        privacy_events.record_throttle(mode, now, self.scope.into());
        privacy_events.record_gar_category(mode, now, self.category);

        let mode = context.mode.as_label();
        let (category, reason) = (self.category, self.reason.as_str());
        if self.scope == ThrottleScope::Cooldown {
            debug!(mode, category, reason, "refused a SoraNet client");
        } else {
            warn!(mode, category, reason, "refused a SoraNet client");
        }
        context.log_reject(remote, reason, self.audit, None, &[]);
    }
}
impl From<CongestionError> for Refusal {
    fn from(error: CongestionError) -> Self {
        const CATEGORY: &str = "throttle.congestion";
        match error {
            CongestionError::GlobalCircuitCapacity { limit } => Self::capacity(
                CATEGORY,
                format!("global circuit capacity reached (limit {limit})"),
                b"capacity exceeded",
            ),
            CongestionError::TooManyCircuits { limit } => Self::capacity(
                CATEGORY,
                format!("circuit limit reached (limit {limit})"),
                b"capacity exceeded",
            ),
            CongestionError::StateUnavailable => Self::capacity(
                CATEGORY,
                "congestion state unavailable".to_owned(),
                b"congestion state unavailable",
            ),
            CongestionError::HandshakeCooldown {
                cooldown_millis,
                observed_gap_millis,
            } => Self {
                scope: ThrottleScope::Cooldown,
                category: "throttle.cooldown",
                reason: format!(
                    "handshake throttled (cooldown {cooldown_millis} ms, gap {observed_gap_millis} ms)"
                ),
                audit: Some(ThrottleAudit {
                    scope: "handshake_cooldown",
                    cooldown: Some(Duration::from_millis(cooldown_millis)),
                    window: None,
                    burst_limit: None,
                    max_entries: None,
                    observed_gap: Some(Duration::from_millis(observed_gap_millis)),
                }),
                close: b"throttled",
            },
        }
    }
}
impl From<CircuitAdmissionError> for Refusal {
    fn from(error: CircuitAdmissionError) -> Self {
        let (category, close): (_, &[u8]) = match error {
            CircuitAdmissionError::ConstantRateNeighborCap { .. } => (
                "throttle.constant_rate_neighbors",
                b"constant-rate capacity exceeded",
            ),
            CircuitAdmissionError::CircuitCapacity { .. }
            | CircuitAdmissionError::MemoryCapacity => {
                ("throttle.congestion", b"capacity exceeded")
            }
            CircuitAdmissionError::StateUnavailable => {
                ("throttle.congestion", b"circuit registry state unavailable")
            }
        };
        Self::capacity(category, error.to_string(), close)
    }
}

/// Why a client that completed the handshake has no circuit.
enum NotAdmitted {
    Limit(Box<Refusal>),
    /// The relay cannot serve the circuit.
    Failure {
        reason: &'static str,
        close: &'static [u8],
    },
}
impl From<CircuitAdmissionError> for NotAdmitted {
    fn from(error: CircuitAdmissionError) -> Self {
        Self::Limit(Box::new(error.into()))
    }
}

/// How a handshake failed, for each of those who hear about it.
struct Failure {
    kind: RejectReason,
    pow: Option<SoranetPowFailureReasonV1>,
    /// For the operator.
    reason: String,
    warnings: Vec<String>,
    /// For the client.
    close: &'static [u8],
    /// The relay could not check the client, so other clients are refused as well.
    relay_fault: bool,
}
impl Failure {
    fn new(kind: RejectReason, reason: String) -> Self {
        Self {
            kind,
            pow: None,
            reason,
            warnings: Vec::new(),
            close: HANDSHAKE_FAILURE,
            relay_fault: false,
        }
    }
}
impl From<&HandshakeError> for Failure {
    fn from(error: &HandshakeError) -> Self {
        match error {
            HandshakeError::Downgrade { warnings, .. } => {
                let warnings = messages(warnings);
                let reason = if warnings.is_empty() {
                    "downgrade".to_owned()
                } else {
                    format!("downgrade: {}", warnings.join("; "))
                };
                Self {
                    warnings,
                    close: b"handshake downgrade",
                    ..Self::new(RejectReason::Downgrade, reason)
                }
            }
            HandshakeError::Pow(error) => {
                let detail = pow_failure_reason(error);
                let reason = format!("pow failure: {error} ({})", detail.as_label());
                Self {
                    pow: Some(detail),
                    ..Self::new(RejectReason::Pow, reason)
                }
            }
            HandshakeError::Puzzle(error) => Self {
                pow: Some(puzzle_failure_reason(error)),
                ..Self::new(RejectReason::Pow, format!("puzzle failure: {error}"))
            },
            HandshakeError::Timeout(_) => Self::new(RejectReason::Timeout, error.to_string()),
            HandshakeError::Vpn(refusal) => Self {
                close: refusal.circuit_end().reason().as_bytes(),
                ..Self::new(RejectReason::Other, error.to_string())
            },
            _ => Self {
                relay_fault: error.is_relay_fault(),
                ..Self::new(RejectReason::Other, error.to_string())
            },
        }
    }
}

fn messages(warnings: &[CapabilityWarning]) -> Vec<String> {
    warnings
        .iter()
        .map(|warning| warning.message.clone())
        .collect()
}
fn whole_millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

impl CircuitContext {
    fn descriptor_commit(&self) -> Option<&[u8]> {
        let commit = self.descriptor_commit.as_slice();
        (!commit.is_empty()).then_some(commit)
    }

    /// Note an attempt that has no circuit.
    fn log_reject(
        &self,
        remote: SocketAddr,
        reason: &str,
        throttle: Option<ThrottleAudit>,
        elapsed_millis: Option<u64>,
        warnings: &[String],
    ) {
        if let Some(log) = self.compliance.as_ref()
            && let Err(error) = log.log_handshake_reject(
                remote,
                self.mode,
                self.descriptor_commit(),
                reason,
                throttle,
                elapsed_millis,
                warnings,
            )
        {
            warn!(%error, "failed to write compliance log entry");
        }
    }

    fn record_failure(&self, failure: &Failure, elapsed_millis: Option<u64>) {
        let now = SystemTime::now();
        self.metrics.record_failure();
        self.privacy
            .record_circuit_rejected(now, failure.kind, elapsed_millis);
        self.privacy_events.record_handshake_failure(
            self.mode.into(),
            now,
            failure.kind.into(),
            failure.pow,
            elapsed_millis,
        );
    }

    /// Account for a connection that ended before its application handshake.
    fn transport_failed(&self, reason: &str) {
        warn!(
            mode = self.mode.as_label(),
            reason, "QUIC connection was not established"
        );
        self.record_failure(&Failure::new(RejectReason::Other, String::new()), None);
    }

    /// Account for a handshake that failed.
    fn handshake_failed(&self, remote: SocketAddr, attempt: &AttemptContext, failure: &Failure) {
        let elapsed = attempt.elapsed();
        let millis = Some(whole_millis(elapsed));
        match failure.kind {
            RejectReason::Timeout => self.dos.record_timeout(attempt, elapsed),
            RejectReason::Pow => self.dos.record_pow_failure(attempt, elapsed),
            RejectReason::Downgrade | RejectReason::Other => {
                self.dos.record_failure(attempt, elapsed);
            }
        }
        if failure.kind == RejectReason::Downgrade {
            if failure.warnings.is_empty() {
                self.metrics.record_downgrade("downgrade");
            }
            for warning in &failure.warnings {
                self.metrics.record_downgrade(warning);
            }
            self.proxy_policy_events
                .record_downgrade(self.mode.into(), SystemTime::now());
        }
        if failure.relay_fault {
            self.metrics.lifecycle().record_admission_fault();
        }
        self.record_failure(failure, millis);
        let reason = failure.reason.as_str();
        warn!(
            target: SORANET_HANDSHAKE_LOG_TARGET,
            mode = self.mode.as_label(),
            reason,
            "handshake failed"
        );
        self.log_reject(remote, reason, None, millis, &failure.warnings);
    }

    /// Count an admitted circuit.
    fn circuit_admitted(
        &self,
        negotiated: &NegotiatedCapabilities,
        suite: HandshakeSuite,
        warnings: &[String],
        handshake_millis: u64,
    ) {
        self.metrics.record_success();
        self.metrics.record_handshake_mode(suite);
        for warning in warnings {
            self.metrics.record_downgrade(warning);
        }
        let active = self.registry.active_len() as u64;
        let now = SystemTime::now();
        self.privacy
            .record_circuit_accepted(now, Some(handshake_millis), Some(active));
        self.privacy_events.record_handshake_success(
            self.mode.into(),
            now,
            Some(handshake_millis),
            Some(active),
        );
        info!(
            target: SORANET_HANDSHAKE_LOG_TARGET,
            mode = self.mode.as_label(),
            kem = %negotiated.kem.id,
            padding = negotiated.padding,
            elapsed_millis = handshake_millis,
            ?warnings,
            "handshake negotiated"
        );
    }

    /// How this relay carries the streams of a circuit with these capabilities.
    fn transport(&self, negotiated: &NegotiatedCapabilities) -> Transport {
        let profile = self.constant_rate_profile;
        match negotiated.constant_rate.map(|capability| capability.mode) {
            Some(ConstantRateMode::Strict) => Transport::Strict(profile),
            Some(ConstantRateMode::BestEffort) => Transport::Streams(Cover::constant_rate(profile)),
            None => Transport::Streams(Cover::padding(
                negotiated.padding,
                Duration::from_millis(self.padding.max_idle_millis),
                self.padding_budget.clone(),
            )),
        }
    }
}

impl RelayRuntime {
    /// Charge the validated source once, before a TLS connection exists.
    ///
    /// TLS failures and clients that stall before their hello still consume the quota.
    pub(super) fn begin_validated_handshake(
        context: &CircuitContext,
        remote: SocketAddr,
    ) -> Option<AttemptContext> {
        let begun = context.dos.begin(remote, context.descriptor_commit());
        begun
            .map_err(|throttle| Refusal::abuse(throttle, &context.dos).record(context, remote))
            .ok()
    }

    /// Carry one connection from its first packet to the last record of its circuit.
    pub(super) async fn handle_incoming(
        incoming: Incoming,
        context: CircuitContext,
        pending: preauth::PendingHandshake,
        signal: ShutdownSignal,
    ) {
        let Some(attempt) = Self::begin_validated_handshake(&context, incoming.remote_address())
        else {
            incoming.refuse();
            return;
        };
        let Some(connection) = Self::connect(incoming, &context, &attempt, &signal).await else {
            return;
        };
        let remote = connection.remote_address();
        if !pending.matches(remote) {
            context.metrics.record_failure();
            connection.close(0u32.into(), b"address changed");
            return;
        }
        if let Some(circuit) =
            Self::establish_circuit(connection, &context, remote, pending, &attempt, &signal).await
        {
            circuit.serve(signal).await;
        }
    }

    /// Complete the TLS handshake. `None` means that the attempt is over and accounted for.
    async fn connect(
        incoming: Incoming,
        context: &CircuitContext,
        attempt: &AttemptContext,
        signal: &ShutdownSignal,
    ) -> Option<Connection> {
        let mut connecting = match incoming.accept() {
            Ok(connecting) => connecting,
            Err(error) => {
                context.transport_failed(&connection_failure(&error));
                return None;
            }
        };
        let connected = tokio::select! {
            biased;
            () = signal.draining() => {
                // The client may have finished its side of the handshake. Only dropping the
                // attempt would end its connection without a reason.
                if let Ok((connection, _)) = connecting.into_0rtt() {
                    connection.close(0u32.into(), STOPPING);
                }
                return None;
            }
            connected = timeout(QUIC_TLS_HANDSHAKE_TIMEOUT, &mut connecting) => connected,
        };
        match connected {
            Ok(Ok(connection)) => Some(connection),
            Ok(Err(error)) => {
                context.dos.record_failure(attempt, attempt.elapsed());
                context.transport_failed(&connection_failure(&error));
                None
            }
            Err(_) => {
                context.dos.record_timeout(attempt, attempt.elapsed());
                context.transport_failed("TLS handshake timed out");
                None
            }
        }
    }

    /// Complete the application handshake and admit the circuit.
    ///
    /// `None` means that the connection is closed and accounted for.
    async fn establish_circuit(
        connection: Connection,
        context: &CircuitContext,
        remote: SocketAddr,
        pending: preauth::PendingHandshake,
        attempt: &AttemptContext,
        signal: &ShutdownSignal,
    ) -> Option<LiveCircuit> {
        let congestion = context.congestion.as_ref();
        let reserved = congestion.map(|congestion| congestion.reserve(remote, Instant::now()));
        let reservation = match reserved.transpose() {
            Ok(reservation) => reservation,
            Err(error) => {
                let refusal = Refusal::from(error);
                refusal.record(context, remote);
                connection.close(0u32.into(), refusal.close);
                return None;
            }
        };
        let handshake = timeout(
            QUIC_APPLICATION_HANDSHAKE_TIMEOUT,
            Self::perform_handshake(&connection, context, attempt),
        );
        let outcome = tokio::select! {
            biased;
            () = signal.draining() => {
                connection.close(0u32.into(), STOPPING);
                return None;
            }
            outcome = handshake => outcome
                .unwrap_or(Err(HandshakeError::Timeout("application handshake"))),
        };
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                let failure = Failure::from(&error);
                context.handshake_failed(remote, attempt, &failure);
                connection.close(0u32.into(), failure.close);
                return None;
            }
        };
        // The rest is the relay's own time.
        let elapsed = attempt.elapsed();
        let circuit = Self::admit_circuit(
            &connection,
            context,
            remote,
            pending,
            reservation,
            outcome,
            whole_millis(elapsed),
        )
        .await;
        match circuit {
            Ok(circuit) => {
                context.dos.record_success(attempt, elapsed);
                Some(circuit)
            }
            Err(NotAdmitted::Limit(refusal)) => {
                refusal.record(context, remote);
                connection.close(0u32.into(), refusal.close);
                None
            }
            Err(NotAdmitted::Failure { reason, close }) => {
                context.metrics.record_failure();
                warn!(mode = context.mode.as_label(), reason, "circuit refused");
                connection.close(0u32.into(), close);
                None
            }
        }
    }

    /// Give a client that completed the handshake its circuit.
    async fn admit_circuit(
        connection: &Connection,
        context: &CircuitContext,
        remote: SocketAddr,
        pending: preauth::PendingHandshake,
        reservation: Option<Reservation>,
        outcome: HandshakeOutcome,
        handshake_millis: u64,
    ) -> Result<LiveCircuit, NotAdmitted> {
        let HandshakeOutcome {
            negotiated,
            session,
            handshake_bytes,
            puzzle_verify_micros,
            vpn,
        } = outcome;
        let registration = context.registry.admit(remote, &negotiated)?;
        let lease = reservation.map(Reservation::into_lease);
        // The registry counts the circuit from here on.
        drop(pending);
        let Ok(record_layer) = RecordLayer::new(session.session_key, RecordEndpoint::Relay) else {
            return Err(NotAdmitted::Failure {
                reason: "the session key does not fit the record layer",
                close: b"invalid record key",
            });
        };
        let warnings = messages(&session.warnings);
        if let Some(log) = context.compliance.as_ref()
            && let Err(error) = log
                .log_handshake_success(
                    remote,
                    context.mode,
                    context.descriptor_commit(),
                    &negotiated,
                    &warnings,
                    session.handshake_suite,
                    handshake_millis,
                    handshake_bytes,
                    puzzle_verify_micros,
                )
                .await
        {
            warn!(%error, "the compliance log did not take the record of a circuit");
            return Err(NotAdmitted::Failure {
                reason: "the circuit has no durable compliance record",
                close: b"relay unavailable",
            });
        }
        // The log states that the circuit begins, so its place states the end from here on.
        let mut place = Place::new(
            registration,
            lease,
            remote,
            context.monitor_resources(session.transcript_hash),
        );
        // The steps above may have outlived the authority of the directory.
        let now = unix_time_ms(SystemTime::now());
        if ensure_transport_trust_current(context.transport_trust.as_deref(), now).is_err() {
            place.ended = "transport_trust_expired";
            return Err(NotAdmitted::Failure {
                reason: "the transport trust has expired",
                close: b"transport trust expired",
            });
        }
        context.circuit_admitted(
            &negotiated,
            session.handshake_suite,
            &warnings,
            handshake_millis,
        );
        Ok(LiveCircuit {
            connection: connection.clone(),
            transport: context.transport(&negotiated),
            record_layer: Arc::new(record_layer),
            vpn,
            place,
        })
    }
}

#[cfg(test)]
mod tests;
