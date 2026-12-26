//! Simple persistence helpers for storing and loading Izanami configurations.
//!
//! The first-release on-disk envelope starts with one required V1 layout byte,
//! is capped at 64 KiB, and caps its tracing filter at 16 KiB. Loads pin one
//! direct regular-file identity, read its exact metadata length plus a growth
//! sentinel, and decode under explicit Norito allocation limits before the
//! configuration can influence a chaos run.
use crate::config::{ChaosConfig, FaultArgs, FaultToggles, IzanamiArgs, WorkloadProfile};
use color_eyre::{Result, eyre::eyre};
use iroha_fs::FileMetadata as Metadata;
use norito::{
    DecodeLimits,
    codec::{Decode, Encode},
};
use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};
use tracing::warn;
const APP_DIR: &str = "izanami";
const CONFIG_FILE: &str = "config.bin";
/// Exact first-release persisted configuration layout.
const CONFIG_WIRE_VERSION_V1: u8 = 1;
/// First-release ceiling for one persisted Izanami configuration frame.
const CONFIG_FILE_MAX_BYTES_V1: usize = 64 * 1024;
/// First-release ceiling for the only variable-width persisted field.
const LOG_FILTER_MAX_BYTES_V1: usize = 16 * 1024;
const STORED_ARGS_DECODE_LIMITS_V1: DecodeLimits = DecodeLimits::new(
    64,
    LOG_FILTER_MAX_BYTES_V1,
    128,
    CONFIG_FILE_MAX_BYTES_V1 * 2,
    16,
);
#[derive(Clone, Debug, Encode, Decode)]
#[norito(decode_from_slice)]
struct StoredArgs {
    peers: u32,
    faulty: u32,
    duration_ms: u64,
    seed: Option<u64>,
    tps: f64,
    max_inflight: u32,
    submitters: u32,
    workload_profile: u8,
    allow_contract_deploy_in_stable: bool,
    log_filter: String,
    fault_min_ms: u64,
    fault_max_ms: u64,
    fault_flags: u8,
    nexus: bool,
    allow_net: bool,
    pipeline_time_ms: Option<u64>,
    target_blocks: Option<u64>,
    progress_interval_ms: u64,
    progress_timeout_ms: u64,
    shutdown_drain_timeout_ms: u64,
    latency_p95_threshold_ms: Option<u64>,
    fault_window_start_ms: Option<u64>,
    fault_window_end_ms: Option<u64>,
    prebuild_tx_buffer: u32,
    prebuild_tx_workers: u32,
    sumeragi_block_max_transactions: u64,
}
fn workload_profile_to_u8(profile: WorkloadProfile) -> u8 {
    match profile {
        WorkloadProfile::Stable => 0,
        WorkloadProfile::Chaos => 1,
    }
}
fn workload_profile_from_u8(value: u8) -> Result<WorkloadProfile> {
    match value {
        0 => Ok(WorkloadProfile::Stable),
        1 => Ok(WorkloadProfile::Chaos),
        _ => Err(eyre!(
            "persisted workload profile {value} is not part of the first-release layout"
        )),
    }
}
fn duration_to_ms(duration: Duration, label: &str) -> Result<u64> {
    u64::try_from(duration.as_millis())
        .map_err(|_| eyre!("{label} {duration:?} too large to persist"))
}
fn maybe_duration_to_ms(duration: Option<Duration>, label: &str) -> Result<Option<u64>> {
    duration
        .map(|value| duration_to_ms(value, label))
        .transpose()
}
impl StoredArgs {
    fn from_args(args: &IzanamiArgs) -> Result<Self> {
        if args.log_filter.len() > LOG_FILTER_MAX_BYTES_V1 {
            return Err(eyre!(
                "log_filter is {} bytes, exceeding the persisted configuration limit of {LOG_FILTER_MAX_BYTES_V1} bytes",
                args.log_filter.len()
            ));
        }
        let peers = u32::try_from(args.peers)
            .map_err(|_| eyre!("peer count {} exceeds persistence limits", args.peers))?;
        let faulty = u32::try_from(args.faulty)
            .map_err(|_| eyre!("faulty count {} exceeds persistence limits", args.faulty))?;
        let duration_ms = duration_to_ms(args.duration, "duration")?;
        let pipeline_time_ms = maybe_duration_to_ms(args.pipeline_time, "pipeline time")?;
        let progress_interval_ms = duration_to_ms(args.progress_interval, "progress interval")?;
        let progress_timeout_ms = duration_to_ms(args.progress_timeout, "progress timeout")?;
        let shutdown_drain_timeout_ms =
            duration_to_ms(args.shutdown_drain_timeout, "shutdown drain timeout")?;
        let latency_p95_threshold_ms =
            maybe_duration_to_ms(args.latency_p95_threshold, "latency p95 threshold")?;
        let fault_window_start_ms =
            maybe_duration_to_ms(args.fault_window_start, "fault window start")?;
        let fault_window_end_ms = maybe_duration_to_ms(args.fault_window_end, "fault window end")?;
        let max_inflight = u32::try_from(args.max_inflight).map_err(|_| {
            eyre!(
                "max_inflight {} exceeds persistence limits",
                args.max_inflight
            )
        })?;
        let submitters = u32::try_from(args.submitters)
            .map_err(|_| eyre!("submitters {} exceeds persistence limits", args.submitters))?;
        let prebuild_tx_buffer = u32::try_from(args.prebuild_tx_buffer).map_err(|_| {
            eyre!(
                "prebuild_tx_buffer {} exceeds persistence limits",
                args.prebuild_tx_buffer
            )
        })?;
        let prebuild_tx_workers = u32::try_from(args.prebuild_tx_workers).map_err(|_| {
            eyre!(
                "prebuild_tx_workers {} exceeds persistence limits",
                args.prebuild_tx_workers
            )
        })?;
        let fault_min_ms = duration_to_ms(args.fault_interval_min, "fault interval min")?;
        let fault_max_ms = duration_to_ms(args.fault_interval_max, "fault interval max")?;
        let stored = Self {
            peers,
            faulty,
            duration_ms,
            seed: args.seed,
            tps: args.tps,
            max_inflight,
            submitters,
            prebuild_tx_buffer,
            prebuild_tx_workers,
            sumeragi_block_max_transactions: args.sumeragi_block_max_transactions,
            workload_profile: workload_profile_to_u8(args.workload_profile),
            allow_contract_deploy_in_stable: args.allow_contract_deploy_in_stable,
            log_filter: args.log_filter.clone(),
            fault_min_ms,
            fault_max_ms,
            fault_flags: args.faults.to_toggles().bits(),
            nexus: args.nexus,
            allow_net: args.allow_net,
            pipeline_time_ms,
            target_blocks: args.target_blocks,
            progress_interval_ms,
            progress_timeout_ms,
            shutdown_drain_timeout_ms,
            latency_p95_threshold_ms,
            fault_window_start_ms,
            fault_window_end_ms,
        };
        stored.validate_persistence_limits()?;
        Ok(stored)
    }
    fn validate_persistence_limits(&self) -> Result<()> {
        if self.log_filter.len() > LOG_FILTER_MAX_BYTES_V1 {
            return Err(eyre!(
                "persisted log_filter is {} bytes, exceeding the {LOG_FILTER_MAX_BYTES_V1}-byte limit",
                self.log_filter.len()
            ));
        }
        Ok(())
    }
    fn into_args(self) -> Result<IzanamiArgs> {
        let to_duration = |ms: u64| -> Result<Duration> { Ok(Duration::from_millis(ms)) };
        let fault_toggles = FaultToggles::try_from_bits(self.fault_flags).ok_or_else(|| {
            eyre!(
                "persisted fault bitset contains unsupported first-release bits: {:#010b}",
                self.fault_flags
            )
        })?;
        Ok(IzanamiArgs {
            tui: false,
            allow_net: self.allow_net,
            peers: self.peers as usize,
            faulty: self.faulty as usize,
            duration: to_duration(self.duration_ms)?,
            pipeline_time: self.pipeline_time_ms.map(Duration::from_millis),
            target_blocks: self.target_blocks,
            progress_interval: Duration::from_millis(self.progress_interval_ms),
            progress_timeout: Duration::from_millis(self.progress_timeout_ms),
            shutdown_drain_timeout: Duration::from_millis(self.shutdown_drain_timeout_ms),
            latency_p95_threshold: self.latency_p95_threshold_ms.map(Duration::from_millis),
            fault_window_start: self.fault_window_start_ms.map(Duration::from_millis),
            fault_window_end: self.fault_window_end_ms.map(Duration::from_millis),
            seed: self.seed,
            tps: self.tps,
            max_inflight: self.max_inflight as usize,
            submitters: self.submitters as usize,
            prebuild_tx_buffer: self.prebuild_tx_buffer as usize,
            prebuild_tx_workers: self.prebuild_tx_workers as usize,
            sumeragi_block_max_transactions: self.sumeragi_block_max_transactions,
            workload_profile: workload_profile_from_u8(self.workload_profile)?,
            allow_contract_deploy_in_stable: self.allow_contract_deploy_in_stable,
            log_filter: self.log_filter,
            fault_interval_min: to_duration(self.fault_min_ms)?,
            fault_interval_max: to_duration(self.fault_max_ms)?,
            faults: FaultArgs::from(fault_toggles),
            nexus: self.nexus,
            diagnostic_dir: None,
        })
    }
}
fn config_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(APP_DIR).join(CONFIG_FILE))
}
/// Per-user configuration directory of this platform, if it can be determined.
///
/// See [`platform_config_dir`]; an empty home directory counts as unknown.
fn config_dir() -> Option<PathBuf> {
    let home = std::env::home_dir().filter(|home| !home.as_os_str().is_empty());
    platform_config_dir(home, |key| std::env::var_os(key))
}
/// Per-user configuration directory on macOS and iOS: `$HOME/Library/Application Support`.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn platform_config_dir(
    home: Option<PathBuf>,
    _var: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    home.map(|home| home.join("Library/Application Support"))
}
/// Per-user configuration directory on Windows: the roaming application data folder named
/// by an absolute `%APPDATA%`.
#[cfg(windows)]
fn platform_config_dir(
    _home: Option<PathBuf>,
    var: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    var("APPDATA")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
}
/// Per-user configuration directory on other systems (XDG base directories): an absolute
/// `$XDG_CONFIG_HOME`, otherwise `$HOME/.config`.
#[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
fn platform_config_dir(
    home: Option<PathBuf>,
    var: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| home.join(".config")))
}
fn same_file_identity(left: &Metadata, right: &Metadata) -> bool {
    left.identity() == right.identity()
}

#[cfg(test)]
#[test]
fn native_config_identity_preserves_aliases_and_bounded_reads() {
    let directory = std::env::temp_dir().join(format!(
        "izanami-native-identity-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&directory).unwrap();
    let first = directory.join("first");
    let second = directory.join("second");
    let alias = directory.join("alias");
    fs::write(&first, b"same bytes").unwrap();
    fs::write(&second, b"same bytes").unwrap();
    fs::hard_link(&first, &alias).unwrap();
    let original = Metadata::symlink_metadata(&first).unwrap();
    let distinct = Metadata::symlink_metadata(&second).unwrap();
    let linked = Metadata::symlink_metadata(&alias).unwrap();
    assert!(!same_file_identity(&original, &distinct));
    assert!(same_file_identity(&original, &linked));
    assert!(!metadata_is_link(&original));
    assert_eq!(read_config_file_bounded(&first).unwrap(), b"same bytes");
    fs::remove_dir_all(directory).unwrap();
}

fn metadata_is_link(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        return metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    }
    #[cfg(not(windows))]
    false
}
fn invalid_config_file(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
/// Open one persisted configuration without following a final-component symlink.
///
/// Directory components may be links (macOS reaches the temporary directory through
/// `/var -> private/var`); the caller checks the named file's identity again after opening.
/// macOS's `O_NOFOLLOW_ANY` (`0x2000_0000`) would instead refuse every path with a linked
/// ancestor.
fn open_config_file(path: &Path) -> io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(iroha_primitives::fs::secure_no_follow_nonblocking_flags());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path)
}
fn read_config_file_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let maximum_u64 = u64::try_from(CONFIG_FILE_MAX_BYTES_V1)
        .expect("fixed Izanami configuration limit fits u64");
    let named_before = Metadata::symlink_metadata(path)?;
    if metadata_is_link(&named_before) || !named_before.is_file() {
        return Err(invalid_config_file(
            "persisted Izanami configuration is not a direct regular file",
        ));
    }
    if named_before.len() > maximum_u64 {
        return Err(invalid_config_file(format!(
            "persisted Izanami configuration exceeds {CONFIG_FILE_MAX_BYTES_V1} bytes"
        )));
    }
    let mut file = open_config_file(path)?;
    let opened_before = Metadata::of(&file)?;
    if metadata_is_link(&opened_before)
        || !opened_before.is_file()
        || !same_file_identity(&named_before, &opened_before)
        || opened_before.len() != named_before.len()
    {
        return Err(invalid_config_file(
            "persisted Izanami configuration changed while opening",
        ));
    }
    let length = usize::try_from(opened_before.len())
        .map_err(|_| invalid_config_file("persisted configuration length exceeds host width"))?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|error| {
        io::Error::other(format!(
            "failed to reserve {length} bytes for persisted Izanami configuration: {error}"
        ))
    })?;
    bytes.resize(length, 0);
    file.read_exact(&mut bytes)?;
    let mut sentinel = [0_u8; 1];
    if file.read(&mut sentinel)? != 0 {
        return Err(invalid_config_file(
            "persisted Izanami configuration grew while being read",
        ));
    }
    let opened_after = Metadata::of(&file)?;
    let named_after = Metadata::symlink_metadata(path)?;
    if metadata_is_link(&named_after)
        || !named_after.is_file()
        || metadata_is_link(&opened_after)
        || !same_file_identity(&opened_before, &opened_after)
        || !same_file_identity(&opened_before, &named_after)
        || opened_after.len() != opened_before.len()
        || named_after.len() != opened_before.len()
    {
        return Err(invalid_config_file(
            "persisted Izanami configuration changed while being read",
        ));
    }
    Ok(bytes)
}
fn decode_stored_args_bounded(bytes: &[u8]) -> Result<StoredArgs> {
    let (&version, payload) = bytes
        .split_first()
        .ok_or_else(|| eyre!("persisted Izanami configuration is empty"))?;
    if version != CONFIG_WIRE_VERSION_V1 {
        return Err(eyre!(
            "unsupported persisted Izanami configuration version {version}; expected {CONFIG_WIRE_VERSION_V1}"
        ));
    }
    let stored = norito::codec::decode_exact_from_slice_with_limits::<StoredArgs>(
        payload,
        STORED_ARGS_DECODE_LIMITS_V1,
    )
    .map_err(|error| eyre!("decode failed: {error}"))?;
    stored.validate_persistence_limits()?;
    Ok(stored)
}
struct FixedCapacityWriter {
    bytes: Vec<u8>,
    maximum: usize,
}
impl FixedCapacityWriter {
    fn new(maximum: usize) -> io::Result<Self> {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(maximum).map_err(|error| {
            io::Error::other(format!(
                "failed to reserve {maximum} bytes for persisted Izanami configuration: {error}"
            ))
        })?;
        Ok(Self { bytes, maximum })
    }
    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}
impl io::Write for FixedCapacityWriter {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        let end = self
            .bytes
            .len()
            .checked_add(input.len())
            .ok_or_else(|| invalid_config_file("persisted configuration length overflow"))?;
        if end > self.maximum {
            return Err(invalid_config_file(
                "persisted configuration encoder exceeded its counted length",
            ));
        }
        self.bytes.extend_from_slice(input);
        Ok(input.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn encode_stored_args_bounded(stored: &StoredArgs) -> Result<Vec<u8>> {
    let payload_bytes = norito::codec::encode_adaptive_into(stored, &mut io::sink())
        .map_err(|error| eyre!("failed to count persisted Izanami configuration: {error}"))?;
    let encoded_bytes = payload_bytes
        .checked_add(1)
        .ok_or_else(|| eyre!("persisted Izanami configuration length overflow"))?;
    if encoded_bytes > CONFIG_FILE_MAX_BYTES_V1 {
        return Err(eyre!(
            "persisted Izanami configuration is {encoded_bytes} bytes, exceeding the {CONFIG_FILE_MAX_BYTES_V1}-byte limit"
        ));
    }
    let mut writer = FixedCapacityWriter::new(encoded_bytes)?;
    io::Write::write_all(&mut writer, &[CONFIG_WIRE_VERSION_V1])?;
    let written = norito::codec::encode_adaptive_into(stored, &mut writer)
        .map_err(|error| eyre!("failed to encode persisted Izanami configuration: {error}"))?;
    let bytes = writer.finish();
    if written != payload_bytes || bytes.len() != encoded_bytes {
        return Err(eyre!(
            "persisted Izanami configuration changed length between encoding passes"
        ));
    }
    Ok(bytes)
}
pub fn load_args() -> Result<Option<IzanamiArgs>> {
    let Some(path) = config_path() else {
        return Ok(None);
    };
    let data = match read_config_file_bounded(&path) {
        Ok(content) => content,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            warn!(
                target: "izanami::persistence",
                path = %path.display(),
                "config dir not readable; skipping persisted settings"
            );
            return Ok(None);
        }
        Err(err) => return Err(err.into()),
    };
    let stored = decode_stored_args_bounded(&data)?;
    stored.into_args().map(Some)
}
pub fn store_args(args: &IzanamiArgs) -> Result<()> {
    let Some(path) = config_path() else {
        return Ok(());
    };
    let mut args_clone = args.clone();
    args_clone.tui = false;
    let stored = StoredArgs::from_args(&args_clone)?;
    let bytes = encode_stored_args_bounded(&stored)?;
    let dir = path.parent().unwrap();
    if let Err(err) = fs::create_dir_all(dir) {
        if err.kind() == io::ErrorKind::PermissionDenied {
            warn!(
                target: "izanami::persistence",
                path = %dir.display(),
                "config dir not writable; skipping persistence"
            );
            return Ok(());
        }
        return Err(err.into());
    }
    if let Err(err) = fs::write(&path, bytes) {
        if err.kind() == io::ErrorKind::PermissionDenied {
            warn!(
                target: "izanami::persistence",
                path = %path.display(),
                "config file not writable; skipping persistence"
            );
            return Ok(());
        }
        return Err(err.into());
    }
    Ok(())
}
pub fn store_config(config: &ChaosConfig) -> Result<()> {
    store_args(&IzanamiArgs::from_config(config))
}
#[cfg(test)]
mod portable_tests {
    use super::*;
    // Without the metadata checks of the bounded reader, only the open flag refuses the link.
    #[cfg(unix)]
    #[test]
    fn config_file_open_itself_refuses_final_component_symlink() -> Result<()> {
        let directory = std::env::temp_dir().join(format!(
            "izanami-open-symlink-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&directory)?;
        let target = directory.join("target.bin");
        let link = directory.join(CONFIG_FILE);
        fs::write(&target, b"config")?;
        std::os::unix::fs::symlink(&target, &link)?;
        let direct = open_config_file(&target);
        let linked = open_config_file(&link);
        fs::remove_dir_all(&directory)?;
        direct?;
        linked.expect_err("open must not follow the symlink");
        Ok(())
    }
    #[test]
    fn stored_args_roundtrip_preserves_fault_window_fields() -> Result<()> {
        let mut args = IzanamiArgs::defaults();
        args.allow_net = true;
        args.fault_window_start = Some(Duration::from_secs(133));
        args.fault_window_end = Some(Duration::from_secs(266));
        args.shutdown_drain_timeout = Duration::from_secs(60);
        args.prebuild_tx_buffer = 1024;
        args.prebuild_tx_workers = 4;
        args.sumeragi_block_max_transactions = 1_536;
        let loaded = StoredArgs::from_args(&args)?.into_args()?;
        assert_eq!(loaded.fault_window_start, args.fault_window_start);
        assert_eq!(loaded.fault_window_end, args.fault_window_end);
        assert_eq!(loaded.shutdown_drain_timeout, args.shutdown_drain_timeout);
        assert_eq!(loaded.prebuild_tx_buffer, args.prebuild_tx_buffer);
        assert_eq!(loaded.prebuild_tx_workers, args.prebuild_tx_workers);
        assert_eq!(
            loaded.sumeragi_block_max_transactions,
            args.sumeragi_block_max_transactions
        );
        Ok(())
    }
    #[test]
    fn persisted_log_filter_limit_accepts_exact_and_rejects_next_byte() -> Result<()> {
        let mut args = IzanamiArgs::defaults();
        args.log_filter = "x".repeat(LOG_FILTER_MAX_BYTES_V1);
        StoredArgs::from_args(&args)?;
        args.log_filter.push('x');
        let error = StoredArgs::from_args(&args).expect_err("oversized filter must fail closed");
        assert!(error.to_string().contains("log_filter"));
        Ok(())
    }
    #[test]
    fn bounded_decoder_rejects_oversized_persisted_filter() -> Result<()> {
        let mut stored = StoredArgs::from_args(&IzanamiArgs::defaults())?;
        stored.log_filter = "x".repeat(LOG_FILTER_MAX_BYTES_V1 + 1);
        let encoded = encode_stored_args_bounded(&stored)?;
        let error = decode_stored_args_bounded(&encoded)
            .expect_err("decoder field budget must reject oversized filter");
        assert!(error.to_string().contains("decode failed"));
        Ok(())
    }
    #[test]
    fn bounded_codec_uses_canonical_wire_bytes() -> Result<()> {
        let stored = StoredArgs::from_args(&IzanamiArgs::defaults())?;
        let canonical = stored.encode();
        let bounded = encode_stored_args_bounded(&stored)?;
        assert_eq!(bounded.first(), Some(&CONFIG_WIRE_VERSION_V1));
        assert_eq!(&bounded[1..], canonical);
        let decoded = decode_stored_args_bounded(&bounded)?;
        assert_eq!(decoded.log_filter, stored.log_filter);
        Ok(())
    }
    #[test]
    fn bounded_decoder_rejects_incomplete_current_schema() -> Result<()> {
        let stored = StoredArgs::from_args(&IzanamiArgs::defaults())?;
        let mut encoded = encode_stored_args_bounded(&stored)?;
        encoded
            .pop()
            .expect("current persisted schema is non-empty");
        let error = decode_stored_args_bounded(&encoded)
            .expect_err("truncated first-release configuration must fail closed");
        assert!(error.to_string().contains("decode failed"));
        Ok(())
    }
    #[test]
    fn bounded_decoder_rejects_missing_or_unknown_version() -> Result<()> {
        let stored = StoredArgs::from_args(&IzanamiArgs::defaults())?;
        let bare = stored.encode();
        assert!(
            decode_stored_args_bounded(&bare).is_err(),
            "bare configuration must not be guessed"
        );

        let error = decode_stored_args_bounded(&[])
            .expect_err("missing persisted version must fail closed");
        assert!(error.to_string().contains("empty"));

        let mut unknown = encode_stored_args_bounded(&stored)?;
        unknown[0] = CONFIG_WIRE_VERSION_V1 + 1;
        let error = decode_stored_args_bounded(&unknown)
            .expect_err("unknown persisted version must fail closed");
        assert!(error.to_string().contains("unsupported"));
        Ok(())
    }
    #[test]
    fn current_version_rejects_retired_fault_bits() -> Result<()> {
        let mut stored = StoredArgs::from_args(&IzanamiArgs::defaults())?;
        stored.fault_flags |= 1 << 7;
        let encoded = encode_stored_args_bounded(&stored)?;
        let error = decode_stored_args_bounded(&encoded)?
            .into_args()
            .expect_err("unknown fault bits must not be silently masked");
        assert!(error.to_string().contains("unsupported first-release bits"));
        Ok(())
    }

    #[test]
    fn current_version_rejects_unknown_workload_profiles() -> Result<()> {
        let mut stored = StoredArgs::from_args(&IzanamiArgs::defaults())?;
        stored.workload_profile = 2;
        let encoded = encode_stored_args_bounded(&stored)?;
        let error = decode_stored_args_bounded(&encoded)?
            .into_args()
            .expect_err("unknown workload profiles must not default to stable");
        assert!(error.to_string().contains("workload profile"));
        Ok(())
    }
}
#[cfg(all(test, unix, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{
        env, fs,
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        sync::{Mutex as StdMutex, OnceLock},
    };
    struct EnvGuard {
        key: &'static str,
        previous: Option<String>,
    }
    impl EnvGuard {
        #[allow(unsafe_code)]
        fn set(key: &'static str, value: &str) -> Self {
            let previous = env::var(key).ok();
            // Safety: test-only environment changes are scoped to the guard.
            unsafe {
                env::set_var(key, value);
            }
            Self { key, previous }
        }
    }
    impl Drop for EnvGuard {
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            if let Some(prev) = &self.previous {
                // Safety: test-only environment changes are scoped to the guard.
                unsafe {
                    env::set_var(self.key, prev);
                }
            } else {
                // Safety: test-only environment changes are scoped to the guard.
                unsafe {
                    env::remove_var(self.key);
                }
            }
        }
    }
    fn env_lock() -> &'static StdMutex<()> {
        static ENV_LOCK: OnceLock<StdMutex<()>> = OnceLock::new();
        ENV_LOCK.get_or_init(|| StdMutex::new(()))
    }
    fn readonly_dir(label: &str) -> Result<PathBuf> {
        let dir = env::temp_dir().join(format!("izanami-{label}-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let mut perms = fs::metadata(&dir)?.permissions();
        perms.set_mode(0o500);
        fs::set_permissions(&dir, perms)?;
        Ok(dir)
    }
    fn restore_dir(path: &PathBuf) -> Result<()> {
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o700);
        fs::set_permissions(path, perms)?;
        let _ = fs::remove_dir_all(path);
        Ok(())
    }
    fn temp_config_dir(label: &str) -> Result<PathBuf> {
        let dir = env::temp_dir().join(format!("izanami-{label}-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }
    #[test]
    fn bounded_config_reader_accepts_exact_limit_and_rejects_next_byte() -> Result<()> {
        let dir = temp_config_dir("bounded-read")?;
        let path = dir.join(CONFIG_FILE);
        let file = fs::File::create(&path)?;
        let maximum_u64 = u64::try_from(CONFIG_FILE_MAX_BYTES_V1)
            .expect("fixed Izanami configuration limit fits u64");
        file.set_len(maximum_u64)?;
        drop(file);
        assert_eq!(
            read_config_file_bounded(&path)?.len(),
            CONFIG_FILE_MAX_BYTES_V1
        );
        fs::File::options()
            .write(true)
            .open(&path)?
            .set_len(maximum_u64 + 1)?;
        let error = read_config_file_bounded(&path).expect_err("max + 1 must fail closed");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[test]
    fn bounded_config_reader_rejects_symlink() -> Result<()> {
        use std::os::unix::fs::symlink;
        let dir = temp_config_dir("symlink-read")?;
        let target = dir.join("target.bin");
        fs::write(&target, b"config")?;
        let link = dir.join(CONFIG_FILE);
        symlink(&target, &link)?;
        let error = read_config_file_bounded(&link).expect_err("symlink must fail closed");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(target)?, b"config");
        fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[test]
    fn oversized_filter_is_rejected_before_config_directory_creation() -> Result<()> {
        let _env_lock = env_lock().lock().expect("env lock");
        let root = temp_config_dir("pre-io-filter")?;
        let config_home = root.join("not-created");
        let _guard = EnvGuard::set("XDG_CONFIG_HOME", config_home.to_string_lossy().as_ref());
        let mut args = IzanamiArgs::defaults();
        args.log_filter = "x".repeat(LOG_FILTER_MAX_BYTES_V1 + 1);
        let error = store_args(&args).expect_err("oversized filter must fail before persistence");
        assert!(error.to_string().contains("log_filter"));
        assert!(!config_home.exists());
        fs::remove_dir_all(root)?;
        Ok(())
    }
    #[test]
    fn store_args_skips_permission_denied() -> Result<()> {
        let _env_lock = env_lock().lock().expect("env lock");
        let dir = readonly_dir("perm-store")?;
        let _guard = EnvGuard::set("XDG_CONFIG_HOME", dir.to_string_lossy().as_ref());
        let args = IzanamiArgs::defaults();
        assert!(store_args(&args).is_ok());
        restore_dir(&dir)?;
        Ok(())
    }
    #[test]
    fn load_args_skips_permission_denied() -> Result<()> {
        let _env_lock = env_lock().lock().expect("env lock");
        let dir = env::temp_dir().join(format!("izanami-perm-load-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let config_dir = dir.join(APP_DIR);
        fs::create_dir_all(&config_dir)?;
        let config_file = config_dir.join(CONFIG_FILE);
        fs::write(&config_file, b"locked")?;
        let mut perms = fs::metadata(&config_file)?.permissions();
        perms.set_mode(0o000);
        fs::set_permissions(&config_file, perms)?;
        let _guard = EnvGuard::set("XDG_CONFIG_HOME", dir.to_string_lossy().as_ref());
        let loaded = load_args()?;
        assert!(loaded.is_none());
        let mut perms = fs::metadata(&config_file)?.permissions();
        perms.set_mode(0o600);
        fs::set_permissions(&config_file, perms)?;
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
    #[test]
    fn store_and_load_roundtrip_persists_progress_settings() -> Result<()> {
        let _env_lock = env_lock().lock().expect("env lock");
        let dir = temp_config_dir("roundtrip")?;
        let _guard = EnvGuard::set("XDG_CONFIG_HOME", dir.to_string_lossy().as_ref());
        let args = IzanamiArgs {
            tui: false,
            allow_net: true,
            peers: 7,
            faulty: 1,
            duration: Duration::from_secs(90),
            pipeline_time: Some(Duration::from_millis(250)),
            target_blocks: Some(42),
            progress_interval: Duration::from_secs(7),
            progress_timeout: Duration::from_secs(55),
            shutdown_drain_timeout: Duration::from_secs(19),
            latency_p95_threshold: Some(Duration::from_millis(900)),
            fault_window_start: Some(Duration::from_secs(13)),
            fault_window_end: Some(Duration::from_secs(26)),
            seed: Some(123),
            tps: 12.5,
            max_inflight: 64,
            submitters: 3,
            prebuild_tx_buffer: 2048,
            prebuild_tx_workers: 6,
            sumeragi_block_max_transactions: 1_536,
            workload_profile: WorkloadProfile::Chaos,
            allow_contract_deploy_in_stable: true,
            log_filter: "debug".to_string(),
            fault_interval_min: Duration::from_secs(3),
            fault_interval_max: Duration::from_secs(9),
            faults: FaultArgs {
                crash_restart: true,
                wipe_storage: false,
                spam_invalid_transactions: true,
                network_latency: false,
                network_partition: true,
                cpu_stress: false,
                disk_saturation: true,
            },
            nexus: true,
            diagnostic_dir: None,
        };
        store_args(&args)?;
        let loaded = load_args()?.expect("persisted args should load");
        assert_eq!(loaded.allow_net, args.allow_net);
        assert_eq!(loaded.peers, args.peers);
        assert_eq!(loaded.faulty, args.faulty);
        assert_eq!(loaded.duration, args.duration);
        assert_eq!(loaded.pipeline_time, args.pipeline_time);
        assert_eq!(loaded.target_blocks, args.target_blocks);
        assert_eq!(loaded.progress_interval, args.progress_interval);
        assert_eq!(loaded.progress_timeout, args.progress_timeout);
        assert_eq!(loaded.shutdown_drain_timeout, args.shutdown_drain_timeout);
        assert_eq!(loaded.latency_p95_threshold, args.latency_p95_threshold);
        assert_eq!(loaded.fault_window_start, args.fault_window_start);
        assert_eq!(loaded.fault_window_end, args.fault_window_end);
        assert_eq!(loaded.seed, args.seed);
        assert_eq!(loaded.tps, args.tps);
        assert_eq!(loaded.max_inflight, args.max_inflight);
        assert_eq!(loaded.submitters, args.submitters);
        assert_eq!(loaded.prebuild_tx_buffer, args.prebuild_tx_buffer);
        assert_eq!(loaded.prebuild_tx_workers, args.prebuild_tx_workers);
        assert_eq!(
            loaded.sumeragi_block_max_transactions,
            args.sumeragi_block_max_transactions
        );
        assert_eq!(loaded.workload_profile, args.workload_profile);
        assert_eq!(
            loaded.allow_contract_deploy_in_stable,
            args.allow_contract_deploy_in_stable
        );
        assert_eq!(loaded.log_filter, args.log_filter);
        assert_eq!(loaded.fault_interval_min, args.fault_interval_min);
        assert_eq!(loaded.fault_interval_max, args.fault_interval_max);
        assert_eq!(
            loaded.faults.to_toggles().bits(),
            args.faults.to_toggles().bits()
        );
        assert_eq!(loaded.nexus, args.nexus);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
#[cfg(test)]
mod config_dir_tests {
    use super::{config_dir, platform_config_dir};
    #[cfg(any(windows, not(any(target_os = "macos", target_os = "ios"))))]
    use std::ffi::OsString;
    use std::path::PathBuf;
    #[test]
    fn config_dir_reads_the_process_environment() {
        let home = std::env::home_dir().filter(|home| !home.as_os_str().is_empty());
        assert_eq!(
            config_dir(),
            platform_config_dir(home, |key| std::env::var_os(key))
        );
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn apple_config_dir_is_application_support() {
        assert_eq!(
            platform_config_dir(Some(PathBuf::from("/Users/u")), |_| None),
            Some(PathBuf::from("/Users/u/Library/Application Support"))
        );
        assert_eq!(platform_config_dir(None, |_| None), None);
    }
    #[cfg(windows)]
    #[test]
    fn windows_config_dir_is_absolute_roaming_app_data() {
        let appdata = |value: &'static str| {
            move |key: &str| (key == "APPDATA").then(|| OsString::from(value))
        };
        assert_eq!(
            platform_config_dir(None, appdata(r"C:\Users\u\AppData\Roaming")),
            Some(PathBuf::from(r"C:\Users\u\AppData\Roaming"))
        );
        assert_eq!(platform_config_dir(None, appdata("relative")), None);
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    #[test]
    fn xdg_config_dir_prefers_an_absolute_config_home() {
        let home = Some(PathBuf::from("/home/u"));
        let config_home = |value: &'static str| {
            move |key: &str| (key == "XDG_CONFIG_HOME").then(|| OsString::from(value))
        };
        assert_eq!(
            platform_config_dir(home.clone(), config_home("/xdg")),
            Some(PathBuf::from("/xdg"))
        );
        for ignored in ["relative", ""] {
            assert_eq!(
                platform_config_dir(home.clone(), config_home(ignored)),
                Some(PathBuf::from("/home/u/.config"))
            );
        }
        assert_eq!(platform_config_dir(None, |_| None), None);
    }
}
