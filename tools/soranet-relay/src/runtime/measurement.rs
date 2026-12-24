//! Bandwidth proofs that measurement clients send over a circuit.
//!
//! A proof counts once, for an incentive epoch near the current one, and only after the
//! compliance log holds its record. Two circuits that hand in the same proof at the same moment
//! can both get a record, but only one of them changes the counters. The log then discards the
//! other proof.
use super::{
    shutdown::ShutdownSignal,
    uptime::{INCENTIVE_EPOCH, unix_secs},
    *,
};
use std::future::Future;

/// The incentive epoch of `wall`.
fn epoch_at(wall: SystemTime) -> u32 {
    u32::try_from(unix_secs(wall) / INCENTIVE_EPOCH).unwrap_or(u32::MAX)
}

/// Why an authentic proof does not count, if it does not.
fn discarded(
    checked: Result<BandwidthProofIngest, IncentiveCapacityError>,
) -> Option<&'static str> {
    use IncentiveCapacityError as Error;
    match checked {
        Ok(BandwidthProofIngest::Accepted) => None,
        Ok(BandwidthProofIngest::Duplicate) => Some("duplicate_measurement"),
        Ok(BandwidthProofIngest::ForeignRelay) => Some("foreign_relay"),
        Err(Error::EpochOutsideWindow { .. } | Error::ClosedEpoch { .. }) => {
            Some("epoch_outside_window")
        }
        Err(Error::MeasurementsPerEpoch { .. } | Error::Allocation) => Some("incentive_capacity"),
    }
}

/// Where the proofs of one circuit go.
struct Intake<'a> {
    performance: &'a Mutex<RelayPerformanceAccumulator>,
    relay_id: RelayId,
    incentives: Option<&'a Arc<IncentiveLogger>>,
    privacy: &'a PrivacyAggregator,
    privacy_events: &'a PrivacyEventBuffer,
    mode: RelayMode,
    compliance: Option<&'a ComplianceLogger>,
    remote: SocketAddr,
}
impl<'a> Intake<'a> {
    fn new(resources: &'a MonitorCircuitResources, remote: SocketAddr) -> Self {
        Self {
            performance: &resources.performance,
            relay_id: resources.relay_id,
            incentives: resources.incentives.as_ref(),
            privacy: &resources.privacy,
            privacy_events: &resources.privacy_events,
            mode: resources.mode,
            compliance: resources.compliance.as_deref(),
            remote,
        }
    }

    /// Take in every frame of one stream. `stopped` ends it between two frames.
    async fn take_stream<R>(
        &self,
        mut stream: R,
        stopped: impl Future<Output = ()>,
    ) -> Result<(), IncentiveStreamError>
    where
        R: AsyncRead + Unpin,
    {
        tokio::pin!(stopped);
        while let Some(frame) = next_frame(&mut stream, stopped.as_mut()).await? {
            self.take(&frame, epoch_at(SystemTime::now())).await?;
        }
        Ok(())
    }

    /// Take in one proof during the epoch `current`.
    ///
    /// # Errors
    /// Refuses a frame that is not an authentic proof for this network, and a proof whose record
    /// is not durable. An authentic proof that does not count is discarded without an error.
    async fn take(&self, frame: &[u8], current: u32) -> Result<(), IncentiveStreamError> {
        let mut rest = frame;
        let proof = norito::with_decode_limits_scope(BANDWIDTH_PROOF_DECODE_LIMITS_V1, || {
            RelayBandwidthProofV1::decode(&mut rest)
        })?;
        if !rest.is_empty() {
            return Err(IncentiveStreamError::TrailingBytes(rest.len()));
        }
        let log = self
            .incentives
            .ok_or(IncentiveStreamError::IncentivesDisabled)?;
        if !log.trusts_verifier(&proof.verifier_id) {
            return Err(IncentiveStreamError::UntrustedVerifier);
        }
        if proof.network_id != log.network_id() {
            return Err(IncentiveStreamError::ForeignNetwork);
        }
        proof
            .verify_signature()
            .map_err(|error| IncentiveStreamError::InvalidSignature(error.to_string()))?;
        let verifier = proof.verifier_id.to_string();

        let checked = self
            .performance
            .lock()
            .await
            .check_bandwidth_proof_at(&proof, current);
        if let Some(reason) = discarded(checked) {
            self.discard(&proof, &verifier, reason).await;
            return Ok(());
        }
        self.record(&proof, &verifier, None)
            .await
            .map_err(IncentiveStreamError::Unrecorded)?;
        // The disk may have taken long enough for another circuit to change the epoch.
        let ingested = self
            .performance
            .lock()
            .await
            .try_ingest_bandwidth_proof_at(&proof, current);
        if let Some(reason) = discarded(ingested) {
            self.discard(&proof, &verifier, reason).await;
            return Ok(());
        }
        debug!(epoch = proof.epoch, "accepted bandwidth proof");
        let now = SystemTime::now();
        self.privacy
            .record_verified_bytes(now, proof.verified_bytes);
        self.privacy_events
            .record_verified_bytes(self.mode.into(), now, proof.verified_bytes);
        write_snapshot(
            self.performance,
            self.relay_id,
            log,
            proof.epoch,
            SnapshotKind::Measurement,
        )
        .await;
        Ok(())
    }

    async fn discard(&self, proof: &RelayBandwidthProofV1, verifier: &str, reason: &'static str) {
        debug!(epoch = proof.epoch, reason, "discarded bandwidth proof");
        if let Err(error) = self.record(proof, verifier, Some(reason)).await {
            warn!(%error, "failed to write compliance log entry");
        }
    }

    /// Record a proof as accepted, or as discarded for a reason.
    async fn record(
        &self,
        proof: &RelayBandwidthProofV1,
        verifier: &str,
        discarded: Option<&'static str>,
    ) -> Result<(), ComplianceError> {
        let Some(log) = self.compliance else {
            return Ok(());
        };
        log.log_bandwidth_proof(
            self.remote,
            self.mode,
            &proof.measurement_id,
            &proof.relay_id,
            proof.epoch,
            proof.verified_bytes,
            proof.confidence.sample_count,
            proof.confidence.jitter_p95_ms,
            proof.confidence.confidence_per_mille,
            proof.issued_at_unix,
            verifier,
            discarded.is_none(),
            discarded,
        )
        .await
    }
}

/// Read the next frame. `None` means that the stream has ended, or that it was `stopped` before a
/// frame began.
async fn next_frame<R>(
    stream: &mut R,
    stopped: impl Future<Output = ()>,
) -> Result<Option<Vec<u8>>, IncentiveStreamError>
where
    R: AsyncRead + Unpin,
{
    let mut length = [0; size_of::<u32>()];
    let begun = tokio::select! {
        // A frame that is already here has begun.
        biased;
        read = stream.read(&mut length[..1]) => read.map_err(IncentiveStreamError::Read)?,
        () = stopped => 0,
    };
    if begun == 0 {
        return Ok(None);
    }
    fill(stream, &mut length[1..]).await?;
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 {
        return Err(IncentiveStreamError::EmptyFrame);
    }
    if length > MAX_BANDWIDTH_PROOF_FRAME_LEN {
        return Err(IncentiveStreamError::FrameTooLarge { length });
    }
    let mut frame = vec![0; length];
    fill(stream, &mut frame).await?;
    Ok(Some(frame))
}

async fn fill<R>(stream: &mut R, buffer: &mut [u8]) -> Result<(), IncentiveStreamError>
where
    R: AsyncRead + Unpin,
{
    let expected = buffer.len();
    let mut received = 0;
    while received < expected {
        match stream.read(&mut buffer[received..]).await {
            Ok(0) => return Err(IncentiveStreamError::UnexpectedEof { expected, received }),
            Ok(read) => received += read,
            Err(error) => return Err(IncentiveStreamError::Read(error)),
        }
    }
    Ok(())
}

/// Write what the relay knows about one epoch to the snapshot log. After a failure the epoch still
/// owes its snapshot, and the uptime tracker tries again.
pub(super) async fn write_snapshot(
    performance: &Mutex<RelayPerformanceAccumulator>,
    relay_id: RelayId,
    log: &Arc<IncentiveLogger>,
    epoch: u32,
    kind: SnapshotKind,
) {
    let summary = match performance.lock().await.owe_snapshot(epoch, kind) {
        Ok(Some(summary)) => summary,
        Ok(None) => return,
        Err(error) => {
            warn!(epoch, %error, "incentive snapshot was not created");
            return;
        }
    };
    let measurements = summary.measurement_ids.len();
    let metrics = snapshot_from_summary(relay_id, summary, kind);
    let log = Arc::clone(log);
    let written = tokio::task::spawn_blocking(move || log.write_snapshot(&metrics)).await;
    let mut epochs = performance.lock().await;
    match written {
        Ok(Ok(())) => epochs.settle_snapshot(epoch, kind, measurements),
        Ok(Err(error)) => {
            epochs.fail_snapshot(epoch);
            warn!(epoch, %error, "incentive snapshot was not written");
        }
        Err(error) => {
            epochs.fail_snapshot(epoch);
            warn!(epoch, %error, "incentive snapshot worker failed");
        }
    }
}

impl RelayRuntime {
    /// Take in the measurement streams of a circuit, one after the other.
    ///
    /// A relay that stops accepts no further stream. The frame that has begun still counts.
    pub(super) async fn ingest_measurement_streams(
        connection: Connection,
        resources: MonitorCircuitResources,
        remote: SocketAddr,
        record_layer: Arc<RecordLayer>,
        signal: ShutdownSignal,
    ) {
        let intake = Intake::new(&resources, remote);
        loop {
            let stream = tokio::select! {
                biased;
                () = signal.draining() => return,
                accepted = connection.accept_uni() => match accepted {
                    Ok(stream) => stream,
                    Err(error) => {
                        let reason = connection_failure(&error);
                        debug!(reason, "no more measurement streams");
                        return;
                    }
                },
            };
            let protection = match record_layer.stream(record_stream_context(stream.id())) {
                Ok(protection) => protection,
                Err(error) => {
                    warn!(%error, "failed to derive measurement record keys");
                    return;
                }
            };
            let stream = RecordReader::new(stream, protection.opener);
            if let Err(error) = intake.take_stream(stream, signal.draining()).await {
                warn!(%error, "failed to ingest blinded bandwidth proof stream");
            }
        }
    }

    /// Take in the frames of one strict measurement lane.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn process_measurement_stream<R>(
        stream: R,
        performance: Arc<Mutex<RelayPerformanceAccumulator>>,
        relay_id: RelayId,
        incentives: Option<Arc<IncentiveLogger>>,
        privacy: Arc<PrivacyAggregator>,
        privacy_events: Arc<PrivacyEventBuffer>,
        mode: RelayMode,
        compliance: Option<Arc<ComplianceLogger>>,
        remote: SocketAddr,
    ) -> Result<(), IncentiveStreamError>
    where
        R: AsyncRead + Unpin,
    {
        let intake = Intake {
            performance: &performance,
            relay_id,
            incentives: incentives.as_ref(),
            privacy: &privacy,
            privacy_events: &privacy_events,
            mode,
            compliance: compliance.as_deref(),
            remote,
        };
        intake.take_stream(stream, std::future::pending()).await
    }
}

#[cfg(test)]
pub(super) mod tests;
