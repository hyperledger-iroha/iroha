//! Relay incentive helpers used to aggregate blinded measurement proofs and uptime reports.
//!
//! The accumulator provides a lightweight in-process view over the measurements required by
//! SNNet-7. It deduplicates measurement flows and tracks the minimum confidence across samples.
//! The relay runtime turns an [`EpochSummary`] into the `RelayEpochMetricsV1` payload of the
//! treasury pipeline.
use iroha_data_model::soranet::{
    incentives::{MeasurementId, RelayBandwidthProofV1},
    prelude::RelayId,
};
use thiserror::Error;
/// Default number of simultaneously retained incentive epochs.
pub const INCENTIVE_DEFAULT_ACTIVE_EPOCHS: usize = 16;
/// First-release hard ceiling for simultaneously retained incentive epochs.
pub const INCENTIVE_MAX_ACTIVE_EPOCHS_V1: usize = 256;
/// Default number of distinct measurement IDs retained per epoch.
pub const INCENTIVE_DEFAULT_MEASUREMENTS_PER_EPOCH: usize = 4_096;
/// First-release aggregate ceiling for retained measurement IDs.
pub const INCENTIVE_MAX_RETAINED_MEASUREMENTS_V1: usize = 65_536;
/// Capacity failures surfaced by the bounded incentive accumulator.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum IncentiveCapacityError {
    /// The epoch is older than every retained epoch and can no longer change.
    #[error("incentive epoch {epoch} is closed; the oldest open epoch is {oldest}")]
    ClosedEpoch { epoch: u32, oldest: u32 },
    /// A proof names an epoch that is not near the current one.
    #[error("incentive epoch {epoch} is outside the open window around epoch {current}")]
    EpochOutsideWindow { epoch: u32, current: u32 },
    /// One epoch reached its configured measurement-ID ceiling.
    #[error("incentive measurement capacity {limit} reached for epoch {epoch}")]
    MeasurementsPerEpoch { epoch: u32, limit: usize },
    /// A bounded collection could not reserve its admitted storage.
    #[error("incentive accumulator memory capacity is unavailable")]
    Allocation,
}
/// Result of admitting one blinded bandwidth proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BandwidthProofIngest {
    /// The proof was new and its counters were applied.
    Accepted,
    /// The same measurement ID was already present in the target epoch.
    Duplicate,
    /// The proof targets another relay.
    ForeignRelay,
}
/// Event that asks for a snapshot file of an epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SnapshotKind {
    /// The epoch or the relay has ended.
    Uptime,
    /// A verifier measured the relay.
    Measurement,
}
impl SnapshotKind {
    const ALL: [Self; 2] = [Self::Uptime, Self::Measurement];
    #[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Uptime => "uptime",
            Self::Measurement => "measurement",
        }
    }
}
/// Per-epoch accumulation of relay performance signals.
#[derive(Debug, Default)]
struct RelayEpochAccumulator {
    uptime_seconds: u64,
    scheduled_uptime_seconds: u64,
    verified_bandwidth_bytes: u128,
    /// Sorted IDs provide deterministic output without infallible tree-node
    /// allocation on admission.
    measurement_ids: Vec<MeasurementId>,
    confidence_floor_per_mille: u16,
    /// Snapshots that no file holds yet, by [`SnapshotKind`].
    owed_snapshots: [bool; SnapshotKind::ALL.len()],
    snapshot_failures: u64,
}
impl RelayEpochAccumulator {
    fn ingest_prepared(&mut self, proof: &RelayBandwidthProofV1, position: usize) {
        self.measurement_ids.insert(position, proof.measurement_id);
        self.verified_bandwidth_bytes = self
            .verified_bandwidth_bytes
            .saturating_add(proof.verified_bytes);
        self.confidence_floor_per_mille = if self.measurement_ids.len() == 1 {
            proof.confidence.confidence_per_mille
        } else {
            self.confidence_floor_per_mille
                .min(proof.confidence.confidence_per_mille)
        };
    }
}
/// Aggregates blinded measurement proofs and uptime counters for a specific relay.
///
/// Only the newest epochs are open. A new epoch closes the oldest one, whose
/// samples the snapshot log already holds. A closed epoch never opens again.
#[derive(Debug)]
pub struct RelayPerformanceAccumulator {
    relay_id: RelayId,
    /// Sorted by epoch for deterministic snapshots and bounded binary search.
    epochs: Vec<(u32, RelayEpochAccumulator)>,
    max_active_epochs: usize,
    max_measurements_per_epoch: usize,
}
/// Snapshot of the relay performance accumulator for telemetry export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpochSummary {
    /// Epoch identifier.
    pub epoch: u32,
    /// Total uptime seconds recorded for the epoch.
    pub uptime_seconds: u64,
    /// Scheduled uptime seconds expected for the epoch.
    pub scheduled_uptime_seconds: u64,
    /// Total verified bandwidth bytes observed during the epoch.
    pub verified_bandwidth_bytes: u128,
    /// Minimum confidence across all accepted bandwidth proofs.
    pub confidence_floor_per_mille: u16,
    /// Measurement identifiers contributing to the epoch summary.
    pub measurement_ids: Vec<MeasurementId>,
    /// Snapshots of the epoch that no file holds yet.
    pub unwritten_snapshots: usize,
    /// Attempts to write a snapshot of the epoch that failed.
    pub snapshot_failures: u64,
}
impl RelayPerformanceAccumulator {
    /// Creates a new accumulator bound to the supplied relay identifier.
    #[must_use]
    pub fn new(relay_id: RelayId) -> Self {
        Self::with_limits(
            relay_id,
            INCENTIVE_DEFAULT_ACTIVE_EPOCHS,
            INCENTIVE_DEFAULT_MEASUREMENTS_PER_EPOCH,
        )
    }
    /// Creates an accumulator with explicit, hard-clamped memory corridors.
    #[must_use]
    pub fn with_limits(
        relay_id: RelayId,
        max_active_epochs: usize,
        max_measurements_per_epoch: usize,
    ) -> Self {
        let max_active_epochs = max_active_epochs.clamp(1, INCENTIVE_MAX_ACTIVE_EPOCHS_V1);
        let max_measurements_per_epoch = max_measurements_per_epoch.clamp(
            1,
            INCENTIVE_MAX_RETAINED_MEASUREMENTS_V1 / max_active_epochs,
        );
        Self {
            relay_id,
            epochs: Vec::new(),
            max_active_epochs,
            max_measurements_per_epoch,
        }
    }
    /// Find the accumulator of `epoch`, or open it and close the oldest epoch
    /// when there is no room for both.
    fn open_epoch(
        &mut self,
        epoch: u32,
    ) -> Result<&mut RelayEpochAccumulator, IncentiveCapacityError> {
        let index = match self
            .epochs
            .binary_search_by_key(&epoch, |(epoch, _)| *epoch)
        {
            Ok(index) => index,
            Err(index) if self.epochs.len() < self.max_active_epochs => {
                self.epochs
                    .try_reserve_exact(1)
                    .map_err(|_| IncentiveCapacityError::Allocation)?;
                self.epochs
                    .insert(index, (epoch, RelayEpochAccumulator::default()));
                index
            }
            Err(0) => {
                return Err(IncentiveCapacityError::ClosedEpoch {
                    epoch,
                    oldest: self.epochs[0].0,
                });
            }
            Err(index) => {
                self.epochs.remove(0);
                self.epochs
                    .insert(index - 1, (epoch, RelayEpochAccumulator::default()));
                index - 1
            }
        };
        Ok(&mut self.epochs[index].1)
    }
    /// Returns the relay identifier tracked by this accumulator.
    #[must_use]
    pub const fn relay_id(&self) -> RelayId {
        self.relay_id
    }
    /// Records that the relay ran for `uptime_seconds` more of an epoch, of
    /// which `elapsed_seconds` have passed so far.
    ///
    /// Time that the relay missed shows as the difference between the two.
    /// Uptime never exceeds the time that has passed, also when the wall clock
    /// is set back and the relay runs through the same minutes twice.
    pub fn try_record_service(
        &mut self,
        epoch: u32,
        uptime_seconds: u64,
        elapsed_seconds: u64,
    ) -> Result<(), IncentiveCapacityError> {
        let accumulator = self.open_epoch(epoch)?;
        accumulator.scheduled_uptime_seconds =
            accumulator.scheduled_uptime_seconds.max(elapsed_seconds);
        accumulator.uptime_seconds = accumulator
            .uptime_seconds
            .saturating_add(uptime_seconds)
            .min(accumulator.scheduled_uptime_seconds);
        Ok(())
    }
    /// Tells what [`Self::try_ingest_bandwidth_proof_at`] would do, and changes nothing.
    ///
    /// # Errors
    /// Reports the limit that keeps the proof out.
    pub fn check_bandwidth_proof_at(
        &self,
        proof: &RelayBandwidthProofV1,
        current: u32,
    ) -> Result<BandwidthProofIngest, IncentiveCapacityError> {
        if proof.relay_id != self.relay_id {
            return Ok(BandwidthProofIngest::ForeignRelay);
        }
        let epoch = proof.epoch;
        let late = usize::try_from(current.saturating_sub(epoch)).unwrap_or(usize::MAX);
        if late >= self.max_active_epochs || epoch > current.saturating_add(1) {
            return Err(IncentiveCapacityError::EpochOutsideWindow { epoch, current });
        }
        let measured = match self
            .epochs
            .binary_search_by_key(&epoch, |(epoch, _)| *epoch)
        {
            Ok(index) => &self.epochs[index].1.measurement_ids,
            Err(0) if self.epochs.len() >= self.max_active_epochs => {
                return Err(IncentiveCapacityError::ClosedEpoch {
                    epoch,
                    oldest: self.epochs[0].0,
                });
            }
            Err(_) => return Ok(BandwidthProofIngest::Accepted),
        };
        if measured.binary_search(&proof.measurement_id).is_ok() {
            return Ok(BandwidthProofIngest::Duplicate);
        }
        if measured.len() >= self.max_measurements_per_epoch {
            return Err(IncentiveCapacityError::MeasurementsPerEpoch {
                epoch,
                limit: self.max_measurements_per_epoch,
            });
        }
        Ok(BandwidthProofIngest::Accepted)
    }
    /// Adds a proof for an epoch near `current`.
    ///
    /// A verifier may report late, and its clock may run ahead by up to one
    /// epoch. Any other epoch is refused, so a proof cannot close the epochs
    /// that this relay still measures.
    ///
    /// # Errors
    /// Reports the limit that keeps the proof out. No counter has changed then.
    pub fn try_ingest_bandwidth_proof_at(
        &mut self,
        proof: &RelayBandwidthProofV1,
        current: u32,
    ) -> Result<BandwidthProofIngest, IncentiveCapacityError> {
        let checked = self.check_bandwidth_proof_at(proof, current)?;
        if checked != BandwidthProofIngest::Accepted {
            return Ok(checked);
        }
        let accumulator = self.open_epoch(proof.epoch)?;
        accumulator
            .measurement_ids
            .try_reserve_exact(1)
            .map_err(|_| IncentiveCapacityError::Allocation)?;
        let position = accumulator
            .measurement_ids
            .partition_point(|measured| *measured < proof.measurement_id);
        accumulator.ingest_prepared(proof, position);
        Ok(BandwidthProofIngest::Accepted)
    }
    fn try_summary(
        epoch: u32,
        accumulator: &RelayEpochAccumulator,
    ) -> Result<EpochSummary, IncentiveCapacityError> {
        let mut measurement_ids = Vec::new();
        measurement_ids
            .try_reserve_exact(accumulator.measurement_ids.len())
            .map_err(|_| IncentiveCapacityError::Allocation)?;
        measurement_ids.extend_from_slice(&accumulator.measurement_ids);
        Ok(EpochSummary {
            epoch,
            uptime_seconds: accumulator.uptime_seconds,
            scheduled_uptime_seconds: accumulator.scheduled_uptime_seconds,
            verified_bandwidth_bytes: accumulator.verified_bandwidth_bytes,
            // A verifier may state more than certainty.
            confidence_floor_per_mille: accumulator.confidence_floor_per_mille.min(1_000),
            measurement_ids,
            unwritten_snapshots: accumulator
                .owed_snapshots
                .iter()
                .filter(|owed| **owed)
                .count(),
            snapshot_failures: accumulator.snapshot_failures,
        })
    }
    #[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
    fn held_epoch(&mut self, epoch: u32) -> Option<&mut RelayEpochAccumulator> {
        let index = self
            .epochs
            .binary_search_by_key(&epoch, |(epoch, _)| *epoch)
            .ok()?;
        Some(&mut self.epochs[index].1)
    }
    /// Take the counters of an epoch for a snapshot file. The file is owed until
    /// [`Self::settle_snapshot`], and forgotten when the epoch closes.
    #[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
    pub(crate) fn owe_snapshot(
        &mut self,
        epoch: u32,
        kind: SnapshotKind,
    ) -> Result<Option<EpochSummary>, IncentiveCapacityError> {
        if let Some(accumulator) = self.held_epoch(epoch) {
            accumulator.owed_snapshots[kind as usize] = true;
        }
        self.summary(epoch)
    }
    /// Note that a file holds the snapshot with this many measurements. A file that misses a
    /// later measurement settles nothing.
    #[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
    pub(crate) fn settle_snapshot(&mut self, epoch: u32, kind: SnapshotKind, measurements: usize) {
        if let Some(accumulator) = self.held_epoch(epoch)
            && accumulator.measurement_ids.len() == measurements
        {
            accumulator.owed_snapshots[kind as usize] = false;
        }
    }
    /// Count a failed attempt to write a snapshot.
    #[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
    pub(crate) fn fail_snapshot(&mut self, epoch: u32) {
        if let Some(accumulator) = self.held_epoch(epoch) {
            accumulator.snapshot_failures = accumulator.snapshot_failures.saturating_add(1);
        }
    }
    /// Snapshots of the open epochs that no file holds yet, oldest first.
    #[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
    pub(crate) fn owed_snapshots(&self) -> Vec<(u32, SnapshotKind)> {
        self.epochs
            .iter()
            .flat_map(|(epoch, accumulator)| {
                SnapshotKind::ALL
                    .into_iter()
                    .filter(move |kind| accumulator.owed_snapshots[*kind as usize])
                    .map(move |kind| (*epoch, kind))
            })
            .collect()
    }
    /// Returns one epoch snapshot without cloning unrelated epochs.
    pub fn summary(&self, epoch: u32) -> Result<Option<EpochSummary>, IncentiveCapacityError> {
        let Ok(index) = self
            .epochs
            .binary_search_by_key(&epoch, |(epoch, _)| *epoch)
        else {
            return Ok(None);
        };
        Self::try_summary(epoch, &self.epochs[index].1).map(Some)
    }
    /// Returns all bounded epoch snapshots with fallible reservations.
    pub fn try_summaries(&self) -> Result<Vec<EpochSummary>, IncentiveCapacityError> {
        let mut summaries = Vec::new();
        summaries
            .try_reserve_exact(self.epochs.len())
            .map_err(|_| IncentiveCapacityError::Allocation)?;
        for (epoch, accumulator) in &self.epochs {
            summaries.push(Self::try_summary(*epoch, accumulator)?);
        }
        Ok(summaries)
    }
    /// Returns a snapshot of the currently accumulated epoch data.
    #[must_use]
    pub fn summaries(&self) -> Vec<EpochSummary> {
        self.try_summaries().unwrap_or_default()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair, Signature};
    use iroha_data_model::account::AccountId;
    use iroha_model_base::metadata::Metadata;
    const RELAY: RelayId = [7_u8; 32];
    fn sample_account(seed: u8) -> AccountId {
        let (public_key, _) = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("derive incentive fixture account key")
            .into_parts();
        AccountId::new(public_key)
    }
    #[test]
    fn sample_account_uses_checked_seed_derivation() {
        let (public_key, _) = KeyPair::try_from_seed(vec![9; 32], Algorithm::Ed25519)
            .expect("derive incentive fixture account key")
            .into_parts();
        assert_eq!(sample_account(9), AccountId::new(public_key));
    }
    fn proof(
        measurement: MeasurementId,
        epoch: u32,
        verified_bytes: u128,
        confidence_per_mille: u16,
    ) -> RelayBandwidthProofV1 {
        let (verifier_key, _) = KeyPair::try_from_seed(vec![1; 32], Algorithm::Ed25519)
            .expect("derive incentive fixture verifier key")
            .into_parts();
        RelayBandwidthProofV1::new(
            iroha_data_model::soranet::incentives::RelayBandwidthProofPayloadV1 {
                network_id: iroha_data_model::NetworkId::from_genesis_hash(
                    iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new([1])),
                ),
                relay_id: RELAY,
                measurement_id: measurement,
                epoch,
                verified_bytes,
                verifier_id: sample_account(1),
                issued_at_unix: 12,
                confidence: iroha_data_model::soranet::prelude::BandwidthConfidenceV1 {
                    sample_count: 16,
                    jitter_p95_ms: 8,
                    confidence_per_mille,
                },
                metadata: Metadata::default(),
            },
            Signature::try_from_bytes(&[1_u8; 64])
                .expect("relay incentive fixture signature is non-empty and nonzero"),
            verifier_key,
        )
    }
    /// Hand in a proof while its epoch is the current one.
    fn ingested(
        accumulator: &mut RelayPerformanceAccumulator,
        proof: &RelayBandwidthProofV1,
    ) -> bool {
        let checked = accumulator.check_bandwidth_proof_at(proof, proof.epoch);
        let ingest = accumulator.try_ingest_bandwidth_proof_at(proof, proof.epoch);
        assert_eq!(checked, ingest, "the check foretells the result");
        ingest == Ok(BandwidthProofIngest::Accepted)
    }
    fn summary(accumulator: &RelayPerformanceAccumulator, epoch: u32) -> Option<EpochSummary> {
        accumulator.summary(epoch).expect("bounded allocation")
    }
    #[test]
    fn accepts_unique_measurements() {
        let mut accumulator = RelayPerformanceAccumulator::new(RELAY);
        assert!(ingested(&mut accumulator, &proof([1; 32], 5, 512, 900)));
        assert!(ingested(&mut accumulator, &proof([2; 32], 5, 1_024, 850)));
        let metrics = summary(&accumulator, 5).expect("epoch exists");
        assert_eq!(metrics.verified_bandwidth_bytes, 1_536);
        assert_eq!(metrics.measurement_ids.len(), 2);
        assert_eq!(metrics.confidence_floor_per_mille, 850);
    }
    #[test]
    fn rejects_duplicate_measurements() {
        let mut accumulator = RelayPerformanceAccumulator::new(RELAY);
        assert!(ingested(&mut accumulator, &proof([3; 32], 5, 512, 900)));
        assert!(!ingested(&mut accumulator, &proof([3; 32], 5, 256, 800)));
        let metrics = summary(&accumulator, 5).expect("epoch exists");
        assert_eq!(metrics.verified_bandwidth_bytes, 512);
        assert_eq!(metrics.confidence_floor_per_mille, 900);
    }
    #[test]
    fn a_summary_never_states_more_than_certainty() {
        let mut accumulator = RelayPerformanceAccumulator::new(RELAY);
        assert!(ingested(&mut accumulator, &proof([1; 32], 5, 512, 1_500)));
        let metrics = summary(&accumulator, 5).expect("epoch exists");
        assert_eq!(metrics.confidence_floor_per_mille, 1_000);
    }
    #[test]
    fn rejects_foreign_relay_proofs() {
        let mut accumulator = RelayPerformanceAccumulator::new(RELAY);
        let mut foreign = proof([4; 32], 5, 256, 900);
        foreign.relay_id = [1_u8; 32];
        assert!(!ingested(&mut accumulator, &foreign));
        assert_eq!(summary(&accumulator, 5), None);
    }
    #[test]
    fn uptime_overflow_saturates() {
        let mut accumulator = RelayPerformanceAccumulator::new(RELAY);
        for uptime in [u64::MAX, 1] {
            accumulator
                .try_record_service(7, uptime, u64::MAX)
                .expect("open epoch");
        }
        let metrics = summary(&accumulator, 7).expect("epoch exists");
        assert_eq!(metrics.uptime_seconds, u64::MAX);
        assert_eq!(metrics.scheduled_uptime_seconds, u64::MAX);
    }
    #[test]
    fn bandwidth_overflow_saturates() {
        let mut accumulator = RelayPerformanceAccumulator::new(RELAY);
        assert!(ingested(
            &mut accumulator,
            &proof([1; 32], 9, u128::MAX, 900)
        ));
        assert!(ingested(&mut accumulator, &proof([2; 32], 9, 1, 850)));
        let metrics = summary(&accumulator, 9).expect("epoch exists");
        assert_eq!(metrics.verified_bandwidth_bytes, u128::MAX);
        assert_eq!(metrics.confidence_floor_per_mille, 850);
    }
    #[test]
    fn exact_measurement_corridor_fails_before_mutation() {
        let mut accumulator = RelayPerformanceAccumulator::with_limits(RELAY, 2, 2);
        assert_eq!(
            accumulator.try_ingest_bandwidth_proof_at(&proof([2; 32], 5, 20, 900), 5),
            Ok(BandwidthProofIngest::Accepted)
        );
        assert_eq!(
            accumulator.try_ingest_bandwidth_proof_at(&proof([1; 32], 5, 10, 800), 5),
            Ok(BandwidthProofIngest::Accepted)
        );
        assert_eq!(
            accumulator.try_ingest_bandwidth_proof_at(&proof([3; 32], 5, 30, 700), 5),
            Err(IncentiveCapacityError::MeasurementsPerEpoch { epoch: 5, limit: 2 })
        );
        let summary = summary(&accumulator, 5).expect("epoch exists");
        assert_eq!(summary.measurement_ids, vec![[1; 32], [2; 32]]);
        assert_eq!(summary.verified_bandwidth_bytes, 30);
    }
    #[test]
    fn service_time_shows_what_the_relay_missed() {
        let mut accumulator = RelayPerformanceAccumulator::new(RELAY);
        let mut record = |uptime, elapsed| {
            accumulator
                .try_record_service(7, uptime, elapsed)
                .expect("open epoch");
            let summary = summary(&accumulator, 7).expect("epoch exists");
            (summary.uptime_seconds, summary.scheduled_uptime_seconds)
        };
        assert_eq!(record(60, 1_260), (60, 1_260), "started 20 minutes late");
        assert_eq!(record(60, 1_320), (120, 1_320));
        assert_eq!(record(60, 900), (180, 1_320), "clock set back");
        assert_eq!(
            record(3_600, 3_600),
            (3_600, 3_600),
            "never above the epoch"
        );
    }
    fn open_epochs(accumulator: &RelayPerformanceAccumulator) -> Vec<u32> {
        accumulator.epochs.iter().map(|(epoch, _)| *epoch).collect()
    }
    #[test]
    fn a_relay_that_never_restarts_keeps_accepting_new_epochs() {
        let mut accumulator = RelayPerformanceAccumulator::with_limits(RELAY, 3, 2);
        for epoch in 0..40 {
            assert_eq!(accumulator.try_record_service(epoch, 60, 60), Ok(()));
            for id in 1..=2 {
                assert_eq!(
                    accumulator
                        .try_ingest_bandwidth_proof_at(&proof([id; 32], epoch, 10, 900), epoch),
                    Ok(BandwidthProofIngest::Accepted)
                );
            }
            assert!(accumulator.epochs.len() <= 3);
        }
        assert_eq!(open_epochs(&accumulator), [37, 38, 39]);
        for summary in accumulator.summaries() {
            assert_eq!(summary.uptime_seconds, 60);
            assert_eq!(summary.verified_bandwidth_bytes, 20);
        }
    }
    #[test]
    fn a_snapshot_is_owed_until_a_file_holds_every_measurement() {
        use SnapshotKind::{Measurement, Uptime};
        let mut accumulator = RelayPerformanceAccumulator::with_limits(RELAY, 2, 2);
        assert!(accumulator.owe_snapshot(7, Uptime).unwrap().is_none());
        accumulator.try_record_service(7, 60, 60).unwrap();
        assert_eq!(accumulator.owed_snapshots(), []);

        assert!(ingested(&mut accumulator, &proof([1; 32], 7, 10, 900)));
        let first = accumulator.owe_snapshot(7, Measurement).unwrap().unwrap();
        assert_eq!((first.unwritten_snapshots, first.snapshot_failures), (1, 0));
        assert!(ingested(&mut accumulator, &proof([2; 32], 7, 10, 900)));
        accumulator.owe_snapshot(7, Measurement).unwrap();
        // The second circuit fails to write. The file of the first one misses its measurement.
        accumulator.fail_snapshot(7);
        accumulator.settle_snapshot(7, Measurement, first.measurement_ids.len());
        accumulator.owe_snapshot(7, Uptime).unwrap();
        assert_eq!(
            accumulator.owed_snapshots(),
            [(7, Uptime), (7, Measurement)]
        );
        accumulator.settle_snapshot(7, Measurement, 2);
        assert_eq!(accumulator.owed_snapshots(), [(7, Uptime)]);
        let left = accumulator.summary(7).unwrap().unwrap();
        assert_eq!((left.unwritten_snapshots, left.snapshot_failures), (1, 1));

        // Epoch 7 leaves the window, so nothing can write it any more.
        for epoch in [8, 9] {
            accumulator.try_record_service(epoch, 60, 60).unwrap();
        }
        assert_eq!(accumulator.owed_snapshots(), []);
        accumulator.fail_snapshot(7);
        accumulator.settle_snapshot(7, Uptime, 2);
        assert_eq!(open_epochs(&accumulator), [8, 9]);
    }
    #[test]
    fn closed_epochs_stay_closed() {
        let mut accumulator = RelayPerformanceAccumulator::with_limits(RELAY, 2, 2);
        for epoch in [5, 7, 8] {
            assert_eq!(accumulator.try_record_service(epoch, 60, 60), Ok(()));
        }
        let closed = |epoch| Err(IncentiveCapacityError::ClosedEpoch { epoch, oldest: 7 });
        assert_eq!(accumulator.try_record_service(5, 60, 60), closed(5));
        assert_eq!(
            accumulator.try_ingest_bandwidth_proof_at(&proof([1; 32], 6, 10, 900), 7),
            Err(IncentiveCapacityError::ClosedEpoch {
                epoch: 6,
                oldest: 7
            })
        );
        assert_eq!(open_epochs(&accumulator), [7, 8]);
    }
    #[test]
    fn proofs_cannot_close_the_epochs_being_measured() {
        let mut accumulator = RelayPerformanceAccumulator::with_limits(RELAY, 3, 4);
        for epoch in [98, 99, 100] {
            assert_eq!(accumulator.try_record_service(epoch, 60, 60), Ok(()));
        }
        for epoch in [0, 97, 102, 1_000, u32::MAX] {
            assert_eq!(
                accumulator.try_ingest_bandwidth_proof_at(&proof([1; 32], epoch, 10, 900), 100),
                Err(IncentiveCapacityError::EpochOutsideWindow {
                    epoch,
                    current: 100
                })
            );
        }
        assert_eq!(open_epochs(&accumulator), [98, 99, 100]);
        for epoch in [98, 100, 101] {
            assert_eq!(
                accumulator.try_ingest_bandwidth_proof_at(&proof([1; 32], epoch, 10, 900), 100),
                Ok(BandwidthProofIngest::Accepted)
            );
        }
        assert_eq!(open_epochs(&accumulator), [99, 100, 101]);
        let mut foreign = proof([2; 32], 0, 10, 900);
        foreign.relay_id = [1; 32];
        assert_eq!(
            accumulator.try_ingest_bandwidth_proof_at(&foreign, 100),
            Ok(BandwidthProofIngest::ForeignRelay)
        );
    }
}
