//! Persistence helper for relay incentive snapshots.
//!
//! Writes Norito-encoded `RelayEpochMetricsV1` payloads to a spool directory so
//! offline auditors can replay the incentive pipeline deterministically.
use crate::{
    error::RelayError,
    incentives::{
        INCENTIVE_DEFAULT_ACTIVE_EPOCHS, INCENTIVE_DEFAULT_MEASUREMENTS_PER_EPOCH,
        INCENTIVE_MAX_ACTIVE_EPOCHS_V1, INCENTIVE_MAX_RETAINED_MEASUREMENTS_V1,
    },
};
use iroha_data_model::{NetworkId, account::AccountId, soranet::incentives::RelayEpochMetricsV1};
use norito::{
    core::to_bytes_bounded,
    derive::{JsonDeserialize, JsonSerialize},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use tracing::warn;
/// A snapshot has this name until it is complete.
const UNFINISHED_PREFIX: &str = ".iroha-incentive-snapshot-";
/// First-release maximum encoded incentive snapshot size.
pub const INCENTIVE_SNAPSHOT_MAX_BYTES_V1: usize = 4 * 1024 * 1024;
/// Maximum number of trusted measurement verifiers accepted by one relay.
pub const INCENTIVE_MAX_TRUSTED_VERIFIERS_V1: usize = 64;
/// Errors surfaced while persisting incentive snapshots.
#[derive(Debug, Error)]
pub enum IncentiveLogError {
    #[error("incentive log I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to encode incentive snapshot: {0}")]
    Encode(String),
    #[error("incentive configuration error: {0}")]
    Config(String),
    #[error("incentive snapshot capacity error: {0}")]
    Capacity(String),
    #[error("incentive snapshot digest cache is poisoned")]
    Poisoned,
}
impl From<IncentiveLogError> for RelayError {
    fn from(err: IncentiveLogError) -> Self {
        RelayError::Logging(err.to_string())
    }
}
/// Configuration for incentive snapshot persistence.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
pub struct IncentiveLogConfig {
    /// Whether incentive snapshots should be written to disk.
    pub enable: bool,
    /// Optional spool directory; defaults to `artifacts/incentives` when enabled.
    pub spool_dir: Option<PathBuf>,
    /// Network whose measurements the relay accepts. Required when `enable` is true.
    pub network_id: Option<NetworkId>,
    /// Maximum simultaneously retained accumulator epochs and logger digests.
    #[norito(default = "IncentiveLogConfig::default_max_active_epochs")]
    pub max_active_epochs: usize,
    /// Maximum distinct measurement IDs retained in any one epoch.
    #[norito(default = "IncentiveLogConfig::default_max_measurements_per_epoch")]
    pub max_measurements_per_epoch: usize,
    /// Canonical set of accounts allowed to sign bandwidth measurements.
    #[norito(default)]
    pub trusted_verifier_ids: BTreeSet<AccountId>,
}
impl Default for IncentiveLogConfig {
    fn default() -> Self {
        Self {
            enable: false,
            spool_dir: None,
            network_id: None,
            max_active_epochs: Self::default_max_active_epochs(),
            max_measurements_per_epoch: Self::default_max_measurements_per_epoch(),
            trusted_verifier_ids: BTreeSet::new(),
        }
    }
}
impl IncentiveLogConfig {
    const DEFAULT_SPOOL_DIR: &'static str = "artifacts/incentives";
    const fn default_max_active_epochs() -> usize {
        INCENTIVE_DEFAULT_ACTIVE_EPOCHS
    }
    const fn default_max_measurements_per_epoch() -> usize {
        INCENTIVE_DEFAULT_MEASUREMENTS_PER_EPOCH
    }
    pub fn new() -> Self {
        Self::default()
    }
    pub fn apply_defaults(&mut self) {
        if self.enable && self.spool_dir.is_none() {
            self.spool_dir = Some(PathBuf::from(Self::DEFAULT_SPOOL_DIR));
        }
        if self.max_active_epochs == 0 {
            self.max_active_epochs = Self::default_max_active_epochs();
        }
        if self.max_measurements_per_epoch == 0 {
            self.max_measurements_per_epoch = Self::default_max_measurements_per_epoch();
        }
    }
    /// Applies defaults and validates the first-release retained-memory geometry.
    pub fn validate(&mut self) -> Result<(), IncentiveLogError> {
        self.apply_defaults();
        if self.max_active_epochs > INCENTIVE_MAX_ACTIVE_EPOCHS_V1 {
            return Err(IncentiveLogError::Config(format!(
                "incentives.max_active_epochs ({}) exceeds the first-release limit of {INCENTIVE_MAX_ACTIVE_EPOCHS_V1}",
                self.max_active_epochs
            )));
        }
        if self.max_measurements_per_epoch > INCENTIVE_MAX_RETAINED_MEASUREMENTS_V1 {
            return Err(IncentiveLogError::Config(format!(
                "incentives.max_measurements_per_epoch ({}) exceeds the first-release limit of {INCENTIVE_MAX_RETAINED_MEASUREMENTS_V1}",
                self.max_measurements_per_epoch
            )));
        }
        if self.trusted_verifier_ids.len() > INCENTIVE_MAX_TRUSTED_VERIFIERS_V1 {
            return Err(IncentiveLogError::Config(format!(
                "incentives.trusted_verifier_ids contains {} entries; the first-release limit is {INCENTIVE_MAX_TRUSTED_VERIFIERS_V1}",
                self.trusted_verifier_ids.len()
            )));
        }
        if self.enable && self.trusted_verifier_ids.is_empty() {
            return Err(IncentiveLogError::Config(
                "incentives.trusted_verifier_ids must contain at least one account when incentive ingestion is enabled"
                    .to_owned(),
            ));
        }
        if self.enable && self.network_id.is_none() {
            return Err(IncentiveLogError::Config(
                "incentives.network_id is required when incentive ingestion is enabled: every measurement is signed for one network"
                    .to_owned(),
            ));
        }
        let retained = self
            .max_active_epochs
            .checked_mul(self.max_measurements_per_epoch)
            .ok_or_else(|| {
                IncentiveLogError::Config(
                    "incentive retained-measurement geometry overflowed".to_owned(),
                )
            })?;
        if retained > INCENTIVE_MAX_RETAINED_MEASUREMENTS_V1 {
            return Err(IncentiveLogError::Config(format!(
                "incentives.max_active_epochs * incentives.max_measurements_per_epoch ({retained}) exceeds the aggregate first-release limit of {INCENTIVE_MAX_RETAINED_MEASUREMENTS_V1}"
            )));
        }
        Ok(())
    }
    pub fn as_logger(
        &self,
        relay_id_hex: &str,
    ) -> Result<Option<IncentiveLogger>, IncentiveLogError> {
        let mut config = self.clone();
        config.validate()?;
        if !config.enable {
            return Ok(None);
        }
        let dir = config
            .spool_dir
            .ok_or_else(|| IncentiveLogError::Config("incentive spool path is missing".into()))?;
        let network_id = config
            .network_id
            .ok_or_else(|| IncentiveLogError::Config("incentive network ID is missing".into()))?;
        Ok(Some(IncentiveLogger::new(
            dir,
            network_id,
            relay_id_hex,
            config.max_active_epochs,
            config.max_measurements_per_epoch,
            config.trusted_verifier_ids,
        )?))
    }
}
/// Last snapshot written for an epoch.
#[derive(Debug, Clone, Copy)]
struct WrittenSnapshot {
    digest: [u8; 32],
    measurements: usize,
    uptime_seconds: u64,
}
impl WrittenSnapshot {
    /// Return whether `metrics` was taken before this snapshot. Both counters only grow while the
    /// accumulator holds an epoch, and it never opens a closed epoch again.
    fn is_newer_than(&self, metrics: &RelayEpochMetricsV1) -> bool {
        metrics.measurement_ids.len() < self.measurements
            || metrics.uptime_seconds < self.uptime_seconds
    }
}
/// Writes Norito-encoded incentive snapshots to disk.
#[derive(Debug)]
pub struct IncentiveLogger {
    spool_dir: PathBuf,
    network_id: NetworkId,
    relay_id_hex: String,
    max_seen_epochs: usize,
    max_measurements_per_epoch: usize,
    trusted_verifier_ids: BTreeSet<AccountId>,
    /// Fully preallocated cache, sorted by epoch.
    seen: Mutex<Vec<(u32, WrittenSnapshot)>>,
    /// Holds the shared lock of [`join_spool`].
    _spool: fs::File,
}
/// Open the spool directory and hold a shared lock on it for as long as this relay writes there.
///
/// A relay that was killed leaves an unfinished file. Such files are removed here, but only under
/// an exclusive lock, which proves that no other relay writes to the directory. Unfinished files
/// harm nobody, so a file system without locks does not stop the relay.
fn join_spool(directory: &Path) -> io::Result<fs::File> {
    let spool = fs::File::open(directory)?;
    let cleaned = match spool.try_lock() {
        Ok(()) => remove_unfinished(directory).and(spool.unlock()),
        Err(fs::TryLockError::WouldBlock) => Ok(()),
        Err(fs::TryLockError::Error(error)) => Err(error),
    };
    // This waits only while another relay that starts removes files.
    if let Err(error) = cleaned.and(spool.lock_shared()) {
        warn!(%error, "unfinished incentive snapshots were not removed");
    }
    Ok(spool)
}
fn remove_unfinished(directory: &Path) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if name
            .as_encoded_bytes()
            .starts_with(UNFINISHED_PREFIX.as_bytes())
            && entry.file_type()?.is_file()
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}
impl IncentiveLogger {
    fn new(
        spool_dir: PathBuf,
        network_id: NetworkId,
        relay_id_hex: &str,
        max_seen_epochs: usize,
        max_measurements_per_epoch: usize,
        trusted_verifier_ids: BTreeSet<AccountId>,
    ) -> Result<Self, IncentiveLogError> {
        if relay_id_hex.len() != 64
            || !relay_id_hex
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(IncentiveLogError::Config(
                "relay incentive log identifier must be exactly 64 lowercase hexadecimal bytes"
                    .to_owned(),
            ));
        }
        let max_seen_epochs = max_seen_epochs.clamp(1, INCENTIVE_MAX_ACTIVE_EPOCHS_V1);
        let mut seen = Vec::new();
        seen.try_reserve_exact(max_seen_epochs).map_err(|_| {
            IncentiveLogError::Capacity("digest cache allocation failed".to_owned())
        })?;
        let mut relay_id = String::new();
        relay_id
            .try_reserve_exact(relay_id_hex.len())
            .map_err(|_| {
                IncentiveLogError::Capacity("relay identifier allocation failed".into())
            })?;
        relay_id.push_str(relay_id_hex);
        fs::create_dir_all(&spool_dir)?;
        let spool = join_spool(&spool_dir)?;
        Ok(Self {
            spool_dir,
            network_id,
            relay_id_hex: relay_id,
            max_seen_epochs,
            max_measurements_per_epoch: max_measurements_per_epoch
                .clamp(1, INCENTIVE_MAX_RETAINED_MEASUREMENTS_V1),
            trusted_verifier_ids,
            seen: Mutex::new(seen),
            _spool: spool,
        })
    }
    /// Return whether the account belongs to the startup-validated verifier roster.
    #[must_use]
    pub fn trusts_verifier(&self, verifier_id: &AccountId) -> bool {
        self.trusted_verifier_ids.contains(verifier_id)
    }
    /// Network for which every accepted measurement must be signed.
    #[must_use]
    pub fn network_id(&self) -> NetworkId {
        self.network_id
    }
    /// Persist a snapshot if it has changed since the last write.
    ///
    /// Circuits take their snapshots under the accumulator lock and write them later, in any
    /// order. A snapshot older than the one already written is skipped, so among the files that
    /// one run of the relay writes for an epoch, the newest holds the largest counters. A restart
    /// begins again from zero, and its files can hold less than those of the run before. After an
    /// error the same snapshot may be written twice, which is better than losing it.
    pub fn write_snapshot(&self, metrics: &RelayEpochMetricsV1) -> Result<(), IncentiveLogError> {
        if metrics.measurement_ids.len() > self.max_measurements_per_epoch {
            return Err(IncentiveLogError::Capacity(format!(
                "epoch {} contains {} measurement IDs; maximum is {}",
                metrics.epoch,
                metrics.measurement_ids.len(),
                self.max_measurements_per_epoch
            )));
        }
        let payload = to_bytes_bounded(metrics, INCENTIVE_SNAPSHOT_MAX_BYTES_V1)
            .map_err(|error| IncentiveLogError::Encode(error.to_string()))?;
        let snapshot = WrittenSnapshot {
            digest: Sha256::digest(&payload).into(),
            measurements: metrics.measurement_ids.len(),
            uptime_seconds: metrics.uptime_seconds,
        };
        let mut guard = self.seen.lock().map_err(|_| IncentiveLogError::Poisoned)?;
        let cached_position = guard.binary_search_by_key(&metrics.epoch, |(epoch, _)| *epoch);
        if let Ok(index) = cached_position
            && (guard[index].1.digest == snapshot.digest || guard[index].1.is_newer_than(metrics))
        {
            return Ok(());
        }
        if cached_position.is_err()
            && guard.len() == self.max_seen_epochs
            && metrics.epoch <= guard[0].0
        {
            return Err(IncentiveLogError::Capacity(format!(
                "epoch {} is outside the newest {} cached epochs",
                metrics.epoch, self.max_seen_epochs
            )));
        }
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros();
        let mut temporary = tempfile::Builder::new()
            .prefix(UNFINISHED_PREFIX)
            .tempfile_in(&self.spool_dir)?;
        temporary.write_all(&payload)?;
        temporary.as_file().sync_all()?;
        const MAX_CREATE_ATTEMPTS: u32 = 1_024;
        for attempt in 0..MAX_CREATE_ATTEMPTS {
            let mut candidate = self.spool_dir.clone();
            let suffix = if attempt == 0 {
                format!(
                    "relay-{}-epoch-{}-{}.to",
                    self.relay_id_hex, metrics.epoch, timestamp
                )
            } else {
                format!(
                    "relay-{}-epoch-{}-{}-{}.to",
                    self.relay_id_hex, metrics.epoch, timestamp, attempt
                )
            };
            candidate.push(suffix);
            match temporary.persist_noclobber(&candidate) {
                Ok(_) => {
                    #[cfg(unix)]
                    fs::File::open(&self.spool_dir)?.sync_all()?;
                    match cached_position {
                        Ok(index) => guard[index].1 = snapshot,
                        Err(mut index) => {
                            if guard.len() == self.max_seen_epochs {
                                guard.remove(0);
                                index = guard
                                    .binary_search_by_key(&metrics.epoch, |(epoch, _)| *epoch)
                                    .unwrap_or_else(|index| index);
                            }
                            guard.insert(index, (metrics.epoch, snapshot));
                        }
                    }
                    return Ok(());
                }
                Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    temporary = error.file;
                    continue;
                }
                Err(error) => return Err(IncentiveLogError::Io(error.error)),
            }
        }
        Err(IncentiveLogError::Capacity(format!(
            "failed to allocate a unique incentive snapshot name after {MAX_CREATE_ATTEMPTS} attempts"
        )))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::soranet::incentives::{RelayComplianceStatusV1, RelayEpochMetricsV1};
    use iroha_model_base::metadata::Metadata;
    use tempfile::TempDir;
    fn network(seed: u8) -> NetworkId {
        NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new([seed]),
        ))
    }
    #[test]
    fn enabled_ingestion_requires_the_network_of_the_relay() {
        let dir = TempDir::new().expect("spool dir");
        let verifier =
            iroha_crypto::KeyPair::try_from_seed(vec![7; 32], iroha_crypto::Algorithm::Ed25519)
                .expect("derive deterministic verifier");
        let mut config = IncentiveLogConfig {
            enable: true,
            spool_dir: Some(dir.path().to_path_buf()),
            trusted_verifier_ids: BTreeSet::from([AccountId::new(verifier.public_key().clone())]),
            ..IncentiveLogConfig::default()
        };
        assert!(matches!(
            config.as_logger(&"ab".repeat(32)),
            Err(IncentiveLogError::Config(message)) if message.contains("incentives.network_id")
        ));
        // A disabled relay needs no network.
        config.enable = false;
        config.validate().expect("disabled ingestion");

        config.enable = true;
        config.network_id = Some(network(1));
        let json = norito::json::to_json(&config).expect("encode config");
        let decoded: IncentiveLogConfig = norito::json::from_str(&json).expect("decode config");
        assert_eq!(decoded, config);
        let logger = decoded
            .as_logger(&"ab".repeat(32))
            .expect("complete configuration")
            .expect("enabled logger");
        assert_eq!(logger.network_id(), network(1));
    }
    fn sample_metrics(epoch: u32) -> RelayEpochMetricsV1 {
        RelayEpochMetricsV1 {
            relay_id: [0x11; 32],
            epoch,
            uptime_seconds: 90,
            scheduled_uptime_seconds: 120,
            verified_bandwidth_bytes: 1_024,
            compliance: RelayComplianceStatusV1::Clean,
            reward_score: 0,
            confidence_floor_per_mille: 875,
            measurement_ids: vec![[0xAA; 32]],
            metadata: Metadata::default(),
        }
    }
    fn logger(
        dir: &TempDir,
        max_seen_epochs: usize,
        max_measurements_per_epoch: usize,
    ) -> IncentiveLogger {
        IncentiveLogger::new(
            dir.path().to_path_buf(),
            network(1),
            &"ab".repeat(32),
            max_seen_epochs,
            max_measurements_per_epoch,
            BTreeSet::new(),
        )
        .expect("create logger")
    }
    #[test]
    fn a_start_removes_unfinished_files_unless_another_relay_writes() {
        let dir = TempDir::new().expect("spool dir");
        let unfinished = dir.path().join(format!("{UNFINISHED_PREFIX}AbCdEf"));
        let kept = ["relay-ab-epoch-7-1.to", ".other"].map(|name| dir.path().join(name));
        for file in kept.iter().chain([&unfinished]) {
            fs::write(file, b"content").expect("write spool file");
        }
        let running = logger(&dir, 2, 2);
        assert!(!unfinished.exists());
        assert!(kept.iter().all(|file| file.exists()));

        // The file may belong to the relay that runs already.
        fs::write(&unfinished, b"partial").expect("write spool file");
        let second = logger(&dir, 2, 2);
        assert!(unfinished.exists());
        drop((running, second));
        logger(&dir, 2, 2)
            .write_snapshot(&sample_metrics(1))
            .expect("write after the start");
        assert!(!unfinished.exists());
        assert_eq!(fs::read_dir(dir.path()).expect("read spool").count(), 3);
    }
    #[test]
    fn deduplicates_snapshots() {
        let dir = TempDir::new().expect("spool dir");
        let logger = logger(&dir, 2, 2);
        let metrics = sample_metrics(1);
        logger.write_snapshot(&metrics).expect("first write");
        logger.write_snapshot(&metrics).expect("deduplicated write");
        let files: Vec<_> = fs::read_dir(dir.path())
            .expect("read dir")
            .collect::<Result<_, _>>()
            .expect("entries");
        assert_eq!(files.len(), 1);
    }
    #[test]
    fn a_snapshot_written_late_does_not_replace_a_newer_one() {
        let dir = TempDir::new().expect("spool dir");
        let logger = logger(&dir, 2, 3);
        let files = || fs::read_dir(dir.path()).expect("read spool").count();
        let mut newest = sample_metrics(1);
        newest.measurement_ids.push([0xBB; 32]);
        newest.verified_bandwidth_bytes = 2_048;
        logger.write_snapshot(&newest).expect("newer snapshot");
        // One measurement less, and the same measurements with less uptime.
        logger
            .write_snapshot(&sample_metrics(1))
            .expect("older snapshot");
        let mut earlier = newest.clone();
        earlier.uptime_seconds -= 1;
        logger.write_snapshot(&earlier).expect("older snapshot");
        assert_eq!(files(), 1);
        // The skipped snapshots do not hold back a newer one or another epoch.
        newest.uptime_seconds += 1;
        logger.write_snapshot(&newest).expect("next snapshot");
        assert_eq!(files(), 2);
        logger
            .write_snapshot(&sample_metrics(2))
            .expect("next epoch");
        assert_eq!(files(), 3);
    }
    #[test]
    fn digest_cache_retains_the_newest_exact_epoch_window() {
        let dir = TempDir::new().expect("spool dir");
        let logger = logger(&dir, 2, 2);
        for epoch in 1..=3 {
            logger
                .write_snapshot(&sample_metrics(epoch))
                .expect("newer epoch must rotate bounded digest cache");
        }
        let guard = logger.seen.lock().expect("digest cache");
        assert_eq!(
            guard.iter().map(|(epoch, _)| *epoch).collect::<Vec<_>>(),
            vec![2, 3]
        );
        drop(guard);
        assert!(matches!(
            logger.write_snapshot(&sample_metrics(1)),
            Err(IncentiveLogError::Capacity(message)) if message.contains("newest 2")
        ));
    }
    #[test]
    fn measurement_overflow_rejects_before_file_creation() {
        let dir = TempDir::new().expect("spool dir");
        let logger = logger(&dir, 2, 1);
        let mut metrics = sample_metrics(1);
        metrics.measurement_ids.push([0xBB; 32]);
        assert!(matches!(
            logger.write_snapshot(&metrics),
            Err(IncentiveLogError::Capacity(message)) if message.contains("maximum is 1")
        ));
        assert_eq!(fs::read_dir(dir.path()).expect("read spool").count(), 0);
    }
}
