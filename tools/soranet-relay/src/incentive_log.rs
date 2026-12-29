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
#[cfg(windows)]
use iroha_fs::{OwnerDirectory, PublishMode, RetainedFile};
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
#[cfg(not(windows))]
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
    #[cfg(not(windows))]
    spool_dir: PathBuf,
    #[cfg(windows)]
    spool: WindowsSpool,
    network_id: NetworkId,
    relay_id_hex: String,
    max_seen_epochs: usize,
    max_measurements_per_epoch: usize,
    trusted_verifier_ids: BTreeSet<AccountId>,
    /// Fully preallocated cache, sorted by epoch.
    seen: Mutex<Vec<(u32, WrittenSnapshot)>>,
    /// Holds the shared lock of [`join_spool`].
    #[cfg(not(windows))]
    _spool: fs::File,
}

/// Windows byte-range locks require a file. All writers in this spool share
/// the same private sidecar, including writers for different relay IDs.
#[cfg(windows)]
const SPOOL_LOCK: &str = ".iroha-incentives.lock";

#[cfg(windows)]
#[derive(Debug)]
struct WindowsSpool {
    directory: OwnerDirectory,
    lock: fs::File,
    #[cfg(test)]
    fail_next_sync: std::sync::atomic::AtomicBool,
}

#[cfg(windows)]
impl WindowsSpool {
    fn join(path: &Path) -> io::Result<Self> {
        let directory = OwnerDirectory::open_or_create(path)?;
        let lock = directory.open_lock(SPOOL_LOCK)?;
        match lock.try_lock() {
            Ok(()) => {
                directory.require_same_lock(SPOOL_LOCK, &lock)?;
                // This lock excludes only incentive writers. Leave other producers'
                // stages in the same directory alone, including iroha_fs temporaries.
                directory.visit_entries(|name| {
                    if let Some(id) = name
                        .as_encoded_bytes()
                        .strip_prefix(UNFINISHED_PREFIX.as_bytes())
                        && id.len() == 32
                        && id
                            .iter()
                            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
                    {
                        directory.require_same_lock(SPOOL_LOCK, &lock)?;
                        directory.remove_private(name)?;
                    }
                    Ok(())
                })?;
                lock.unlock()?;
            }
            Err(fs::TryLockError::WouldBlock) => {}
            Err(fs::TryLockError::Error(error)) => return Err(error),
        }
        lock.lock_shared()?;
        directory.require_same_lock(SPOOL_LOCK, &lock)?;
        Ok(Self {
            directory,
            lock,
            #[cfg(test)]
            fail_next_sync: std::sync::atomic::AtomicBool::new(false),
        })
    }

    fn create_stage(&self) -> io::Result<(String, RetainedFile)> {
        for _ in 0..128 {
            let name = format!("{UNFINISHED_PREFIX}{:032x}", rand::random::<u128>());
            match RetainedFile::create_new_private(self.directory.path().join(&name)) {
                Ok(file) => return Ok((name, file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "incentive snapshot staging names exhausted",
        ))
    }

    fn publish(&self, name: &str, payload: &[u8]) -> io::Result<()> {
        let verify = || self.directory.require_same_lock(SPOOL_LOCK, &self.lock);
        verify()?;
        let (stage, mut file) = self.create_stage()?;
        let publication = (|| {
            self.directory
                .require_same_regular_file(&stage, file.file())?;
            file.file_mut().write_all(payload)?;
            #[cfg(test)]
            if self
                .fail_next_sync
                .swap(false, std::sync::atomic::Ordering::Relaxed)
            {
                return Err(io::ErrorKind::StorageFull.into());
            }
            file.file().sync_all()?;
            verify()?;
            file.rename_custody_file(&stage, name, PublishMode::CreateNew)
        })();
        if let Err(error) = publication {
            // The retained writer refuses disposal after a native rename, even
            // if the rename's final validation failed. Never unlink by path.
            let discarded = file.remove_custody_file(&stage);
            self.directory.sync()?;
            verify()?;
            discarded.map_err(|cleanup| {
                io::Error::other(format!(
                    "snapshot publication failed ({error}), cannot discard stage: {cleanup}"
                ))
            })?;
            return Err(error);
        }
        file.file().sync_all()?;
        self.directory.sync()?;
        file.revalidate()?;
        verify()
    }
}

/// Open the spool directory and hold a shared lock on it for as long as this relay writes there.
///
/// A relay that was killed leaves an unfinished file. Such files are removed here, but only under
/// an exclusive lock, which proves that no other relay writes to the directory. Unfinished files
/// harm nobody, so a file system without locks does not stop the relay.
#[cfg(not(windows))]
fn join_spool(directory: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(directory)?;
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
#[cfg(not(windows))]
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
        #[cfg(not(windows))]
        let spool = join_spool(&spool_dir)?;
        Ok(Self {
            #[cfg(not(windows))]
            spool_dir,
            #[cfg(windows)]
            spool: WindowsSpool::join(&spool_dir)?,
            network_id,
            relay_id_hex: relay_id,
            max_seen_epochs,
            max_measurements_per_epoch: max_measurements_per_epoch
                .clamp(1, INCENTIVE_MAX_RETAINED_MEASUREMENTS_V1),
            trusted_verifier_ids,
            seen: Mutex::new(seen),
            #[cfg(not(windows))]
            _spool: spool,
        })
    }

    /// Refuse one staging-file sync without displacing the retained spool.
    #[cfg(all(windows, test))]
    pub(crate) fn fail_next_snapshot_sync(&self) {
        self.spool
            .fail_next_sync
            .store(true, std::sync::atomic::Ordering::Relaxed);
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
        #[cfg(not(windows))]
        let mut temporary = {
            let mut file = tempfile::Builder::new()
                .prefix(UNFINISHED_PREFIX)
                .tempfile_in(&self.spool_dir)?;
            file.write_all(&payload)?;
            file.as_file().sync_all()?;
            file
        };
        const MAX_CREATE_ATTEMPTS: u32 = 1_024;
        for attempt in 0..MAX_CREATE_ATTEMPTS {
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
            #[cfg(not(windows))]
            if let Err(error) = temporary.persist_noclobber(self.spool_dir.join(&suffix)) {
                if error.error.kind() == io::ErrorKind::AlreadyExists {
                    temporary = error.file;
                    continue;
                }
                return Err(IncentiveLogError::Io(error.error));
            }
            #[cfg(unix)]
            fs::File::open(&self.spool_dir)?.sync_all()?;
            #[cfg(windows)]
            if let Err(error) = self.spool.publish(&suffix, &payload) {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    continue;
                }
                return Err(IncentiveLogError::Io(error));
            }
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
        Err(IncentiveLogError::Capacity(format!(
            "failed to allocate a unique incentive snapshot name after {MAX_CREATE_ATTEMPTS} attempts"
        )))
    }
}
/// Inventory every entry other than the Windows lock, including any leaked staging file.
#[cfg(test)]
pub(crate) fn test_spool_entries(directory: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(directory)
        .expect("read spool")
        .map(|entry| entry.expect("spool entry"));
    #[cfg(windows)]
    let entries = entries.filter(|entry| entry.file_name() != SPOOL_LOCK);
    entries.map(|entry| entry.path()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{PrivateTestDir, private_test_tempdir_in};
    use iroha_data_model::soranet::incentives::{RelayComplianceStatusV1, RelayEpochMetricsV1};
    use iroha_model_base::metadata::Metadata;
    fn network(seed: u8) -> NetworkId {
        NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new([seed]),
        ))
    }
    #[test]
    fn enabled_ingestion_requires_the_network_of_the_relay() {
        let dir = private_test_tempdir_in(std::env::temp_dir());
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
        dir: &PrivateTestDir,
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
        let dir = private_test_tempdir_in(std::env::temp_dir());
        let abandon_stage = || {
            #[cfg(not(windows))]
            {
                let path = dir.path().join(format!("{UNFINISHED_PREFIX}AbCdEf"));
                fs::write(&path, b"partial").expect("write spool file");
                path
            }
            #[cfg(windows)]
            {
                let spool = WindowsSpool::join(dir.path()).expect("join spool");
                let (name, mut file) = spool.create_stage().expect("exclusive stage");
                file.file_mut().write_all(b"partial").expect("write stage");
                dir.path().join(name)
            }
        };
        let unfinished = abandon_stage();
        let kept = ["relay-ab-epoch-7-1.to", ".other"].map(|name| dir.path().join(name));
        for file in &kept {
            fs::write(file, b"content").expect("write spool file");
        }
        let running = logger(&dir, 2, 2);
        assert!(!unfinished.exists());
        assert!(kept.iter().all(|file| file.exists()));

        // The file may belong to the relay that runs already.
        let unfinished = abandon_stage();
        let second = logger(&dir, 2, 2);
        assert!(unfinished.exists());
        drop((running, second));
        logger(&dir, 2, 2)
            .write_snapshot(&sample_metrics(1))
            .expect("write after the start");
        assert!(!unfinished.exists());
        assert_eq!(test_spool_entries(dir.path()).len(), 3);
    }

    #[cfg(windows)]
    #[test]
    fn windows_spool_reclaims_only_its_own_private_stages() -> io::Result<()> {
        let dir = private_test_tempdir_in(std::env::temp_dir());
        let unrelated = [
            ".iroha-fs-42-7.tmp".to_owned(),
            format!("{UNFINISHED_PREFIX}abc"),
            format!("{UNFINISHED_PREFIX}{:032X}", u128::MAX),
            format!("{UNFINISHED_PREFIX}{:032x}.other", 1),
        ];
        for name in &unrelated {
            let mut file = RetainedFile::create_new_private(dir.path().join(name))?;
            file.file_mut().write_all(b"unrelated")?;
        }
        let mut live = RetainedFile::create_new_private(dir.path().join(".iroha-fs-42-8.tmp"))?;
        live.file_mut().write_all(b"in progress")?;
        let spool = WindowsSpool::join(dir.path())?;
        let (name, mut stage) = spool.create_stage()?;
        stage.file_mut().write_all(b"pending")?;
        let path = dir.path().join(name);
        assert!(fs::rename(&path, dir.path().join("displaced")).is_err());
        drop(stage);
        drop(spool);
        let reopened = WindowsSpool::join(dir.path())?;
        assert!(!path.exists());
        live.revalidate()?;
        for name in &unrelated {
            assert_eq!(fs::read(dir.path().join(name))?, b"unrelated");
        }
        assert_eq!(test_spool_entries(dir.path()).len(), unrelated.len() + 1);
        drop(reopened);

        // Even an exact incentive name cannot authorize removal of a shared file.
        let original = dir.path().join(&unrelated[0]);
        fs::hard_link(&original, &path)?;
        assert!(WindowsSpool::join(dir.path()).is_err());
        assert_eq!(fs::read(&original)?, b"unrelated");
        assert_eq!(fs::read(&path)?, b"unrelated");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_spool_pins_its_originals_and_never_replaces_a_snapshot() -> io::Result<()> {
        let dir = private_test_tempdir_in(std::env::temp_dir());
        let lock = dir.path().join(SPOOL_LOCK);
        let unrelated = dir.path().join(".iroha-fs-42-other.tmp");
        fs::write(&unrelated, b"unrelated")?;
        let spool = WindowsSpool::join(dir.path())?;
        let contender = spool.directory.open_existing_lock(SPOOL_LOCK)?;
        assert!(matches!(
            contender.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        drop(contender);
        assert!(fs::rename(&lock, dir.path().join("moved.lock")).is_err());
        assert!(fs::rename(dir.path(), dir.path().with_file_name("moved")).is_err());
        let name = "relay-ab-epoch-7-1.to";
        spool.publish(name, b"first")?;
        assert_eq!(
            spool.publish(name, b"next").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(&*spool.directory.read_regular(name, 5)?, b"first");
        assert_eq!(fs::read(&unrelated)?, b"unrelated");
        assert_eq!(test_spool_entries(dir.path()).len(), 2);
        drop(spool);

        fs::hard_link(&lock, dir.path().join("alias.lock"))?;
        assert!(WindowsSpool::join(dir.path()).is_err());
        Ok(())
    }
    #[test]
    fn deduplicates_snapshots() {
        let dir = private_test_tempdir_in(std::env::temp_dir());
        let logger = logger(&dir, 2, 2);
        let metrics = sample_metrics(1);
        logger.write_snapshot(&metrics).expect("first write");
        logger.write_snapshot(&metrics).expect("deduplicated write");
        let files = test_spool_entries(dir.path());
        assert_eq!(files.len(), 1);
    }
    #[test]
    fn a_snapshot_written_late_does_not_replace_a_newer_one() {
        let dir = private_test_tempdir_in(std::env::temp_dir());
        let logger = logger(&dir, 2, 3);
        let files = || test_spool_entries(dir.path()).len();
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
        let dir = private_test_tempdir_in(std::env::temp_dir());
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
        let dir = private_test_tempdir_in(std::env::temp_dir());
        let logger = logger(&dir, 2, 1);
        let mut metrics = sample_metrics(1);
        metrics.measurement_ids.push([0xBB; 32]);
        assert!(matches!(
            logger.write_snapshot(&metrics),
            Err(IncentiveLogError::Capacity(message)) if message.contains("maximum is 1")
        ));
        assert!(test_spool_entries(dir.path()).is_empty());
    }
}
