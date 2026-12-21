//! Configuration handling for the SoraNet relay daemon.
use crate::{
    capability::{self, ConstantRateMode, GreaseEntry},
    checked_ed25519_verifying_key_from_bytes,
    constant_rate::{CONSTANT_RATE_CELL_BYTES, ConstantRateProfileName},
    incentive_log::IncentiveLogConfig,
    token_tool::read_revocation_file,
};
use ed25519_dalek::VerifyingKey;
use hex::FromHexError;
use iroha_crypto::{
    Algorithm, PrivateKey, PublicKey,
    soranet::{
        certificate::{RelayCertificateBundleV2, SRC_V2_MAX_BUNDLE_BYTES},
        handshake::{HandshakeSuite, update_suite_list},
        pow, puzzle,
        replay::REPLAY_LEDGER_MAX_ENTRIES_V1,
        token::{
            AdmissionTokenVerifier, PersistentTokenStore, TOKEN_STORE_MAX_ENTRIES_V1, TokenStore,
            TokenStoreLimits,
        },
    },
};
use iroha_data_model::soranet::{
    privacy_metrics::SoranetPrivacyModeV1,
    vpn::{VPN_CELL_LEN, VpnExitClassV1, VpnRouteV1},
};
use iroha_fs::FileMetadata;
use norito::{
    DecodeLimits,
    derive::{JsonDeserialize, JsonSerialize},
    json,
};
use soranet_pq::MlDsaSuite;
#[cfg(any(unix, test))]
use std::fs;
use std::{
    collections::BTreeSet,
    fmt,
    fs::{File, OpenOptions},
    io::{self, Read as _},
    net::{IpAddr, SocketAddr},
    num::NonZeroU32,
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use thiserror::Error;
use tokio_tungstenite::tungstenite::http::Uri;
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
const ED25519_IDENTITY_SEED_LEN_V1: usize = 32;
// First-release admission limits for operator-controlled relay artifacts. The
// 1 MiB config corridor fits 8,192 inline 32-byte revocations (the existing
// replay-store capacity) plus the rest of the config. Its 128 KiB field limit
// permits syntactic admission of a u16-sized hex field; handshake validation
// separately enforces the smaller aggregate capability-vector wire limit.
const RELAY_CONFIG_JSON_MAX_BYTES_V1: usize = 1024 * 1024;
const RELAY_CONFIG_JSON_MAX_FIELD_BYTES_V1: usize = 128 * 1024;
const RELAY_CONFIG_JSON_MAX_TOTAL_STRING_BYTES_V1: usize = 768 * 1024;
pub(crate) const RELAY_CONFIG_JSON_MAX_SEQUENCE_ELEMENTS_V1: usize = 8_192;
const RELAY_CONFIG_JSON_MAX_TOTAL_ELEMENTS_V1: usize = 32_768;
const RELAY_CONFIG_JSON_MAX_ALLOCATED_BYTES_V1: usize = 8 * 1024 * 1024;
const RELAY_CONFIG_JSON_MAX_DEPTH_V1: usize = 32;
// RelayDescriptorManifestV1 carries one exact two-signing-key identity object.
// Its largest field is the 4,032-byte ML-DSA-65 private key encoded as 8,064
// hex characters; the complete mandatory key material occupies 8,128 hex
// characters before member names and JSON punctuation.
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
const DESCRIPTOR_MANIFEST_JSON_MAX_BYTES_V1: usize = 16 * 1024;
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
const DESCRIPTOR_MANIFEST_JSON_MAX_FIELD_BYTES_V1: usize = 8 * 1024;
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
const DESCRIPTOR_MANIFEST_JSON_MAX_TOTAL_STRING_BYTES_V1: usize = 12 * 1024;
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
const DESCRIPTOR_MANIFEST_JSON_MAX_SEQUENCE_ELEMENTS_V1: usize = 8;
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
const DESCRIPTOR_MANIFEST_JSON_MAX_TOTAL_ELEMENTS_V1: usize = 16;
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
const DESCRIPTOR_MANIFEST_JSON_MAX_ALLOCATED_BYTES_V1: usize = 128 * 1024;
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
const DESCRIPTOR_MANIFEST_JSON_MAX_DEPTH_V1: usize = 4;
fn absolute_replay_state_path(path: &Path) -> io::Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    Ok(std::env::current_dir()?.join(path))
}
const RELAY_CONFIG_JSON_DECODE_LIMITS_V1: DecodeLimits = DecodeLimits::new(
    RELAY_CONFIG_JSON_MAX_SEQUENCE_ELEMENTS_V1,
    RELAY_CONFIG_JSON_MAX_FIELD_BYTES_V1,
    RELAY_CONFIG_JSON_MAX_TOTAL_ELEMENTS_V1,
    RELAY_CONFIG_JSON_MAX_ALLOCATED_BYTES_V1,
    RELAY_CONFIG_JSON_MAX_DEPTH_V1,
);
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
const DESCRIPTOR_MANIFEST_JSON_DECODE_LIMITS_V1: DecodeLimits = DecodeLimits::new(
    DESCRIPTOR_MANIFEST_JSON_MAX_SEQUENCE_ELEMENTS_V1,
    DESCRIPTOR_MANIFEST_JSON_MAX_FIELD_BYTES_V1,
    DESCRIPTOR_MANIFEST_JSON_MAX_TOTAL_ELEMENTS_V1,
    DESCRIPTOR_MANIFEST_JSON_MAX_ALLOCATED_BYTES_V1,
    DESCRIPTOR_MANIFEST_JSON_MAX_DEPTH_V1,
);
const fn relay_config_json_preflight_limits_v1() -> json::JsonPreflightLimits {
    json::JsonPreflightLimits::new(
        RELAY_CONFIG_JSON_MAX_BYTES_V1,
        RELAY_CONFIG_JSON_MAX_TOTAL_ELEMENTS_V1.saturating_add(1),
        RELAY_CONFIG_JSON_MAX_BYTES_V1,
        RELAY_CONFIG_JSON_MAX_FIELD_BYTES_V1,
        RELAY_CONFIG_JSON_MAX_TOTAL_STRING_BYTES_V1,
        RELAY_CONFIG_JSON_MAX_SEQUENCE_ELEMENTS_V1,
        RELAY_CONFIG_JSON_MAX_TOTAL_ELEMENTS_V1,
        RELAY_CONFIG_JSON_MAX_TOTAL_ELEMENTS_V1,
        RELAY_CONFIG_JSON_MAX_TOTAL_ELEMENTS_V1,
        RELAY_CONFIG_JSON_MAX_DEPTH_V1,
    )
}
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
const fn descriptor_manifest_json_preflight_limits_v1() -> json::JsonPreflightLimits {
    json::JsonPreflightLimits::new(
        DESCRIPTOR_MANIFEST_JSON_MAX_BYTES_V1,
        DESCRIPTOR_MANIFEST_JSON_MAX_TOTAL_ELEMENTS_V1.saturating_add(1),
        DESCRIPTOR_MANIFEST_JSON_MAX_BYTES_V1,
        DESCRIPTOR_MANIFEST_JSON_MAX_FIELD_BYTES_V1,
        DESCRIPTOR_MANIFEST_JSON_MAX_TOTAL_STRING_BYTES_V1,
        DESCRIPTOR_MANIFEST_JSON_MAX_SEQUENCE_ELEMENTS_V1,
        DESCRIPTOR_MANIFEST_JSON_MAX_TOTAL_ELEMENTS_V1,
        DESCRIPTOR_MANIFEST_JSON_MAX_TOTAL_ELEMENTS_V1,
        DESCRIPTOR_MANIFEST_JSON_MAX_TOTAL_ELEMENTS_V1,
        DESCRIPTOR_MANIFEST_JSON_MAX_DEPTH_V1,
    )
}
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) const O_NOFOLLOW_FLAG: i32 = 0x0000_0100;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) const O_NOFOLLOW_FLAG: i32 = 0x0002_0000;
#[cfg(any(
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
pub(crate) const O_NOFOLLOW_FLAG: i32 = 0x0000_0100;
#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))
))]
compile_error!("soranet-relay requires a defined no-follow open flag on this Unix target");
#[cfg(windows)]
fn config_file_is_reparse_point(metadata: &FileMetadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}
#[cfg(not(windows))]
fn config_file_is_reparse_point(_metadata: &FileMetadata) -> bool {
    false
}
fn validate_direct_regular_file(metadata: &FileMetadata, artifact: &str) -> io::Result<()> {
    if metadata.file_type().is_symlink()
        || config_file_is_reparse_point(metadata)
        || !metadata.file_type().is_file()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{artifact} must be a direct regular file with a stable identity"),
        ));
    }
    Ok(())
}
#[cfg(unix)]
fn open_direct_regular_file(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(O_NOFOLLOW_FLAG);
    options.open(path)
}
#[cfg(windows)]
fn open_direct_regular_file(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    options.open(path)
}
#[cfg(not(any(unix, windows)))]
fn open_direct_regular_file(_path: &Path) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "stable direct-file opens are unavailable on this platform",
    ))
}
#[cfg(unix)]
fn config_file_metadata_unchanged(left: &FileMetadata, right: &FileMetadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    left.identity() == right.identity()
        && left.len() == right.len()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
        && left.mode() == right.mode()
}
#[cfg(windows)]
fn config_file_metadata_unchanged(left: &FileMetadata, right: &FileMetadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    left.identity() == right.identity()
        && left.links() == right.links()
        && left.file_size() == right.file_size()
        && left.last_write_time() == right.last_write_time()
        && left.creation_time() == right.creation_time()
        && left.file_attributes() == right.file_attributes()
}
#[cfg(not(any(unix, windows)))]
fn config_file_metadata_unchanged(_left: &FileMetadata, _right: &FileMetadata) -> bool {
    false
}
#[cfg(unix)]
fn validate_private_file_permissions(metadata: &FileMetadata, artifact: &str) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let owner = metadata.uid();
    let effective_uid = effective_uid()?;
    if owner != effective_uid && owner != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{artifact} must be owned by the effective user ({effective_uid}) or root, not UID {owner}"
            ),
        ));
    }
    if metadata.nlink() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{artifact} must have exactly one hard link"),
        ));
    }
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{artifact} must have no group or other permissions on Unix"),
        ));
    }
    Ok(())
}
#[cfg(unix)]
fn validate_trusted_config_file_permissions(
    metadata: &FileMetadata,
    artifact: &str,
) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    let owner = metadata.uid();
    let effective_uid = effective_uid()?;
    if owner != effective_uid && owner != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{artifact} must be owned by the effective user ({effective_uid}) or root, not UID {owner}"
            ),
        ));
    }
    if metadata.nlink() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{artifact} must have exactly one hard link"),
        ));
    }
    if metadata.permissions().mode() & 0o022 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{artifact} must not be group- or other-writable on Unix"),
        ));
    }
    Ok(())
}
#[cfg(unix)]
pub(crate) fn effective_uid() -> io::Result<u32> {
    use std::os::unix::fs::MetadataExt as _;

    Ok(tempfile::tempfile()?.metadata()?.uid())
}
#[cfg(unix)]
const fn trusted_private_ancestor(owner: u32, mode: u32, effective_uid: u32) -> bool {
    let trusted_owner = owner == effective_uid || owner == 0;
    let rejects_unsafe_writes = mode & 0o022 == 0 || (owner == 0 && mode & 0o1000 != 0);
    trusted_owner && rejects_unsafe_writes
}
#[cfg(unix)]
fn trusted_private_file_path(path: &Path, artifact: &str) -> io::Result<PathBuf> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{artifact} path must be absolute"),
        ));
    }
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{artifact} path must name a file"),
        )
    })?;
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{artifact} path must have a parent directory"),
        )
    })?;
    // Resolve the parent once, then use only the canonical path. This permits
    // system-owned aliases such as macOS `/var` while preventing later swaps of
    // an untrusted alias from redirecting the file open.
    let canonical_parent = fs::canonicalize(parent)?;
    let effective_uid = effective_uid()?;
    for ancestor in canonical_parent.ancestors() {
        let metadata = fs::symlink_metadata(ancestor)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{artifact} parent {} must be a direct directory",
                    ancestor.display()
                ),
            ));
        }
        let owner = metadata.uid();
        if !trusted_private_ancestor(owner, metadata.permissions().mode(), effective_uid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{artifact} parent {} must be owned by the effective user or root and must not be unsafely writable",
                    ancestor.display()
                ),
            ));
        }
    }
    Ok(canonical_parent.join(file_name))
}
#[cfg(unix)]
fn trusted_config_file_path(path: &Path, artifact: &str) -> io::Result<PathBuf> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{artifact} path must be absolute"),
        ));
    }
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{artifact} path must name a file"),
        )
    })?;
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{artifact} path must have a parent directory"),
        )
    })?;
    // Resolve the parent once and use only the resolved path for every later
    // metadata check/open. This safely permits fixed system aliases such as
    // macOS `/var -> /private/var` without reopening through that alias.
    let canonical_parent = fs::canonicalize(parent)?;
    let effective_uid = effective_uid()?;
    for ancestor in canonical_parent.ancestors() {
        let metadata = fs::symlink_metadata(ancestor)?;
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || !trusted_private_ancestor(
                metadata.uid(),
                metadata.permissions().mode(),
                effective_uid,
            )
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{artifact} parent {} must be a trusted direct directory without unsafe writes",
                    ancestor.display()
                ),
            ));
        }
    }
    Ok(canonical_parent.join(file_name))
}
#[cfg(unix)]
pub(crate) fn trusted_vpn_backend_socket_path(
    path: &Path,
    expected_backend_uid: u32,
) -> io::Result<PathBuf> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "VPN backend Unix socket path must be absolute",
        ));
    }
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "VPN backend Unix socket path must name a socket",
        )
    })?;
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "VPN backend Unix socket path must have a parent directory",
        )
    })?;
    // Resolve the parent once and retain only the canonical path. The runtime
    // repeats this custody check immediately after connecting, before sending
    // any bootstrap bytes.
    let canonical_parent = fs::canonicalize(parent)?;
    let effective_uid = effective_uid()?;
    for ancestor in canonical_parent.ancestors() {
        let metadata = fs::symlink_metadata(ancestor)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "VPN backend Unix socket parent {} must be a direct directory",
                    ancestor.display()
                ),
            ));
        }
        let owner = metadata.uid();
        let trusted_owner = owner == 0 || owner == effective_uid || owner == expected_backend_uid;
        let root_owned_sticky_boundary = owner == 0 && metadata.permissions().mode() & 0o1000 != 0;
        if !trusted_owner
            || metadata.permissions().mode() & 0o022 != 0 && !root_owned_sticky_boundary
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "VPN backend Unix socket parent {} must be owned by root, the relay user, or the pinned backend UID and must not be unsafely writable",
                    ancestor.display()
                ),
            ));
        }
    }
    Ok(canonical_parent.join(file_name))
}
#[cfg(not(unix))]
pub(crate) fn trusted_vpn_backend_socket_path(
    _path: &Path,
    _expected_backend_uid: u32,
) -> io::Result<PathBuf> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "VPN backend Unix socket custody cannot be verified on this platform",
    ))
}
#[cfg(unix)]
pub(crate) fn trusted_private_directory_path(path: &Path, artifact: &str) -> io::Result<PathBuf> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{artifact} path must be absolute"),
        ));
    }
    let named = fs::symlink_metadata(path)?;
    if named.file_type().is_symlink() || !named.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{artifact} must be an existing direct directory"),
        ));
    }
    let canonical = fs::canonicalize(path)?;
    let effective_uid = effective_uid()?;
    for ancestor in canonical.ancestors() {
        let metadata = fs::symlink_metadata(ancestor)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{artifact} ancestor {} must be a direct directory",
                    ancestor.display()
                ),
            ));
        }
        if !trusted_private_ancestor(metadata.uid(), metadata.permissions().mode(), effective_uid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{artifact} ancestor {} must be owned by the effective user or root and must not be unsafely writable",
                    ancestor.display()
                ),
            ));
        }
    }
    let leaf = fs::symlink_metadata(&canonical)?;
    if leaf.uid() != effective_uid || leaf.permissions().mode() & 0o777 != 0o700 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{artifact} {} must be owned by the effective user with mode 0700",
                canonical.display()
            ),
        ));
    }
    Ok(canonical)
}
#[cfg(windows)]
fn absolute_custody_path<'a>(path: &'a Path, artifact: &str) -> io::Result<&'a Path> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{artifact} path must be absolute"),
        ));
    }
    Ok(path)
}
/// Retain the existing private NTFS directory for the whole storage operation.
#[cfg(windows)]
pub(crate) fn open_trusted_private_directory(
    path: &Path,
    artifact: &str,
) -> io::Result<iroha_fs::PrivateDirectory> {
    iroha_fs::PrivateDirectory::open(absolute_custody_path(path, artifact)?)
}
#[cfg(windows)]
pub(crate) fn trusted_private_directory_path(path: &Path, artifact: &str) -> io::Result<PathBuf> {
    // Configuration keeps only the name. Storage must acquire and retain its own owner.
    Ok(open_trusted_private_directory(path, artifact)?
        .path()
        .to_owned())
}
#[cfg(not(any(unix, windows)))]
pub(crate) fn trusted_private_directory_path(_path: &Path, artifact: &str) -> io::Result<PathBuf> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "{artifact} cannot be used securely on this platform because Unix owner/mode custody checks are unavailable"
        ),
    ))
}
#[derive(Clone, Copy)]
enum DirectRegularFilePolicy {
    Ambient,
    Private,
    TrustedConfig,
}
#[cfg(test)]
static BOUNDED_FILE_READ_REPLACEMENT: Mutex<Option<(PathBuf, PathBuf)>> = Mutex::new(None);
#[cfg(test)]
fn replace_bounded_file_for_test(path: &Path) -> io::Result<()> {
    let replacement = {
        let mut hook = BOUNDED_FILE_READ_REPLACEMENT
            .lock()
            .expect("bounded file race hook lock");
        if hook.as_ref().is_some_and(|(expected, _)| expected == path) {
            hook.take().map(|(_, replacement)| replacement)
        } else {
            None
        }
    };
    if let Some(replacement) = replacement {
        fs::rename(replacement, path)?;
    }
    Ok(())
}
/// Read one immutable snapshot without trusting path metadata or allocating
/// from a changing file length. Reading exactly the descriptor length and one
/// growth byte supplies the max+1 probe without a collect-before-cap step.
pub fn read_bounded_direct_regular_file(
    path: &Path,
    maximum: usize,
    artifact: &str,
) -> io::Result<Vec<u8>> {
    read_bounded_direct_regular_file_with_policy(
        path,
        maximum,
        artifact,
        DirectRegularFilePolicy::Ambient,
    )
}
/// Read one immutable private-file snapshot with the same bounds and direct
/// identity checks as [`read_bounded_direct_regular_file`].
///
/// Every Unix metadata observation in the open/read chain must have no group or other permission
/// bits. On Windows the retained NTFS file must belong to the relay user and have a protected
/// user-only DACL. Both policies bind custody to the descriptor supplying the returned bytes.
pub fn read_bounded_private_regular_file(
    path: &Path,
    maximum: usize,
    artifact: &str,
) -> io::Result<PrivateFileBytes> {
    read_bounded_direct_regular_file_with_policy(
        path,
        maximum,
        artifact,
        DirectRegularFilePolicy::Private,
    )
    .map(PrivateFileBytes)
}
/// An owner for bytes read from a private file.
///
/// The type is deliberately non-cloneable and redacts debug output. Its drop
/// path overwrites the entire allocation, including spare capacity.
pub struct PrivateFileBytes(Vec<u8>);
impl PrivateFileBytes {
    /// Overwrite the owned allocation immediately while retaining the owner.
    pub fn clear(&mut self) {
        clear_sensitive_bytes(&mut self.0);
        self.0.clear();
    }
}
impl From<Vec<u8>> for PrivateFileBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}
impl AsRef<[u8]> for PrivateFileBytes {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}
impl std::ops::Deref for PrivateFileBytes {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        self.0.as_slice()
    }
}
impl fmt::Debug for PrivateFileBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted private file bytes>")
    }
}
impl Drop for PrivateFileBytes {
    fn drop(&mut self) {
        self.clear();
    }
}
/// Overwrite every byte in a sensitive vector's allocation.
///
/// The logical length is preserved, but spare capacity is initialized and
/// cleared as well so previously truncated credentials cannot survive until
/// the allocation is reused.
pub fn clear_sensitive_bytes(bytes: &mut Vec<u8>) {
    let initialized_len = bytes.len();
    bytes.resize(bytes.capacity(), 0);
    zeroize::Zeroize::zeroize(bytes.as_mut_slice());
    bytes.truncate(initialized_len);
}
/// Read a trusted relay configuration snapshot.
///
/// The complete parent chain and single-link leaf must have trusted owners and
/// exclude unsafe writes. Unix checks user/root ownership and mode bits. Windows
/// retains the NTFS chain and checks user/system ownership and native DACLs.
/// Broader read access is allowed because the configuration is not itself
/// secret, but its pinned WSS origins are security authority.
pub fn read_bounded_trusted_config_file(
    path: &Path,
    maximum: usize,
    artifact: &str,
) -> io::Result<Vec<u8>> {
    read_bounded_direct_regular_file_with_policy(
        path,
        maximum,
        artifact,
        DirectRegularFilePolicy::TrustedConfig,
    )
}
fn read_bounded_direct_regular_file_with_policy(
    path: &Path,
    maximum: usize,
    artifact: &str,
    policy: DirectRegularFilePolicy,
) -> io::Result<Vec<u8>> {
    // Pin every ancestor and exclude write/delete sharing before inspecting
    // the leaf. Never reopen the selected name for the actual read.
    #[cfg(windows)]
    let retained = match policy {
        DirectRegularFilePolicy::Ambient => None,
        DirectRegularFilePolicy::Private => Some(iroha_fs::RetainedFile::open_private(
            absolute_custody_path(path, artifact)?,
        )?),
        DirectRegularFilePolicy::TrustedConfig => Some(iroha_fs::RetainedFile::open_regular(
            absolute_custody_path(path, artifact)?,
        )?),
    };
    #[cfg(windows)]
    if let Some(mut retained) = retained {
        let opened = FileMetadata::of(retained.file())?;
        validate_direct_regular_file(&opened, artifact)?;
        validate_file_size(&opened, maximum, artifact)?;
        #[cfg(test)]
        replace_bounded_file_for_test(path)?;
        let bytes = read_bounded_file_bytes(retained.file_mut(), &opened, maximum, artifact)?;
        // Recheck the native snapshot, DACL, link count, name and ancestry while
        // the buffer is still scrubbed automatically on every failure.
        retained.revalidate()?;
        return Ok(bytes.into_vec());
    }
    #[cfg(not(any(unix, windows)))]
    if !matches!(policy, DirectRegularFilePolicy::Ambient) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("{artifact} requires native owner and file custody checks"),
        ));
    }
    #[cfg(unix)]
    let trusted_path = match policy {
        DirectRegularFilePolicy::Ambient => None,
        DirectRegularFilePolicy::Private => Some(trusted_private_file_path(path, artifact)?),
        DirectRegularFilePolicy::TrustedConfig => Some(trusted_config_file_path(path, artifact)?),
    };
    #[cfg(unix)]
    let path = trusted_path.as_deref().unwrap_or(path);
    let validate = |metadata: &FileMetadata| -> io::Result<()> {
        validate_direct_regular_file(metadata, artifact)?;
        #[cfg(unix)]
        match policy {
            DirectRegularFilePolicy::Ambient => {}
            DirectRegularFilePolicy::Private => {
                validate_private_file_permissions(metadata, artifact)?;
            }
            DirectRegularFilePolicy::TrustedConfig => {
                validate_trusted_config_file_permissions(metadata, artifact)?;
            }
        }
        Ok(())
    };
    let before = FileMetadata::symlink_metadata(path)?;
    validate(&before)?;
    validate_file_size(&before, maximum, artifact)?;
    #[cfg(test)]
    replace_bounded_file_for_test(path)?;
    let mut file = open_direct_regular_file(path)?;
    let opened = FileMetadata::of(&file)?;
    validate(&opened)?;
    if !config_file_metadata_unchanged(&before, &opened) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{artifact} changed between inspection and open"),
        ));
    }
    let bytes = read_bounded_file_bytes(&mut file, &opened, maximum, artifact)?;
    let after_file = FileMetadata::of(&file)?;
    let after_path = FileMetadata::symlink_metadata(path)?;
    validate(&after_file)?;
    validate(&after_path)?;
    if !config_file_metadata_unchanged(&opened, &after_file)
        || !config_file_metadata_unchanged(&opened, &after_path)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{artifact} changed while being read"),
        ));
    }
    Ok(bytes.into_vec())
}
fn validate_file_size(metadata: &FileMetadata, maximum: usize, artifact: &str) -> io::Result<()> {
    if metadata.len() > u64::try_from(maximum).unwrap_or(u64::MAX) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{artifact} is {} bytes; first-release limit is {maximum} bytes",
                metadata.len()
            ),
        ));
    }
    Ok(())
}
fn read_bounded_file_bytes(
    file: &mut File,
    opened: &FileMetadata,
    maximum: usize,
    artifact: &str,
) -> io::Result<SensitiveReadBuffer> {
    let expected_len = usize::try_from(opened.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{artifact} length is not representable on this host"),
        )
    })?;
    if expected_len > maximum {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{artifact} exceeds the first-release {maximum}-byte limit"),
        ));
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(expected_len).map_err(|error| {
        io::Error::new(
            io::ErrorKind::OutOfMemory,
            format!("failed to reserve {expected_len} bytes for {artifact}: {error}"),
        )
    })?;
    bytes.resize(expected_len, 0);
    let mut bytes = SensitiveReadBuffer(bytes);
    file.read_exact(&mut bytes.0).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{artifact} changed length while being read"),
            )
        } else {
            error
        }
    })?;
    let mut growth_probe = SensitiveReadProbe([0_u8; 1]);
    if file.read(&mut growth_probe.0)? != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{artifact} grew while being read or exceeds its {maximum}-byte limit"),
        ));
    }
    Ok(bytes)
}
struct SensitiveReadBuffer(Vec<u8>);
impl SensitiveReadBuffer {
    fn clear(&mut self) {
        clear_sensitive_bytes(&mut self.0);
    }
    fn into_vec(mut self) -> Vec<u8> {
        std::mem::take(&mut self.0)
    }
}
impl Drop for SensitiveReadBuffer {
    fn drop(&mut self) {
        self.clear();
    }
}
struct SensitiveReadProbe([u8; 1]);
impl SensitiveReadProbe {
    fn clear(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}
impl Drop for SensitiveReadProbe {
    fn drop(&mut self) {
        self.clear();
    }
}
fn validate_config_list_len(field: &str, length: usize) -> Result<(), String> {
    if length > RELAY_CONFIG_JSON_MAX_SEQUENCE_ELEMENTS_V1 {
        return Err(format!(
            "{field} contains {length} entries; first-release limit is {RELAY_CONFIG_JSON_MAX_SEQUENCE_ELEMENTS_V1}"
        ));
    }
    Ok(())
}
const DEFAULT_PRIVACY_BUCKET_SECS: u64 = 60;
const DEFAULT_VPN_BACKEND_ENDPOINT: &str = "unix:/run/sora-vpn-backend.sock";
const VPN_SHARED_SECRET_FILE_MAX_BYTES_V1: usize = 65;
const DEFAULT_PRIVACY_MIN_HANDSHAKES: u64 = 12;
const DEFAULT_PRIVACY_FLUSH_DELAY_BUCKETS: u64 = 1;
const DEFAULT_PRIVACY_FORCE_FLUSH_BUCKETS: u64 = 6;
const DEFAULT_PRIVACY_MAX_COMPLETED_BUCKETS: usize = 60;
const DEFAULT_PRIVACY_EXPECTED_SHARES: u16 = 2;
const DEFAULT_PRIVACY_EVENT_BUFFER_CAPACITY: usize = 4_096;
/// Maximum first-release age, in buckets, of open privacy aggregates.
pub const PRIVACY_MAX_OPEN_BUCKETS_V1: u64 = 256;
/// Maximum first-release number of completed privacy buckets retained in memory.
pub const PRIVACY_MAX_COMPLETED_BUCKETS_V1: usize = 256;
/// Maximum first-release capacity of either in-memory privacy event queue.
pub const PRIVACY_EVENT_BUFFER_MAX_CAPACITY_V1: usize = 16_384;
/// Maximum first-release collector contributions retained for one privacy bucket.
pub const PRIVACY_MAX_EXPECTED_SHARES_V1: u16 = 16;
/// Maximum first-release entries retained by either admission quota tracker.
pub const QUOTA_TRACKER_MAX_ENTRIES_V1: usize = 65_536;
/// Maximum first-release number of simultaneously active relay circuits.
pub const CONGESTION_MAX_ACTIVE_CIRCUITS_V1: usize = 65_536;
const DEFAULT_VPN_CELL_SIZE_BYTES: u16 = 1_024;
const DEFAULT_VPN_PACING_MILLIS: u64 = 25;
const DEFAULT_VPN_PADDING_BUDGET_MS: u16 = 15;
const DEFAULT_VPN_COVER_TO_DATA_PER_MILLE: u16 = 250;
const DEFAULT_VPN_HEARTBEAT_MILLIS: u16 = 500;
const DEFAULT_VPN_COVER_BURST_CELLS: u16 = 3;
const DEFAULT_VPN_COVER_JITTER_MILLIS: u16 = 10;
/// Maximum cover-cell burst accepted by the first-release relay scheduler.
pub const VPN_MAX_COVER_BURST_CELLS_V1: u16 = 64;
const DEFAULT_VPN_EXIT_CLASS: &str = "standard";
const DEFAULT_VPN_LEASE_SECS: u32 = 10 * 60;
const DEFAULT_VPN_DNS_PUSH_INTERVAL_SECS: u32 = 90;
const DEFAULT_VPN_USAGE_VOUCHER_CREDIT_WINDOW_BYTES: u64 = 1_048_576;
const DEFAULT_VPN_USAGE_VOUCHER_MAX_AGE_MS: u64 = 5_000;
const DEFAULT_VPN_USAGE_VOUCHER_SETUP_TIMEOUT_MS: u64 = 30_000;
const VPN_USAGE_VOUCHER_MIN_CREDIT_WINDOW_BYTES_V1: u64 = 256 * 1_024;
const VPN_USAGE_VOUCHER_MAX_CREDIT_WINDOW_BYTES_V1: u64 = 16 * 1_048_576;
const VPN_USAGE_VOUCHER_MIN_AGE_MS_V1: u64 = 2_000;
const VPN_USAGE_VOUCHER_MAX_AGE_MS_V1: u64 = 30_000;
const VPN_USAGE_VOUCHER_MAX_SETUP_TIMEOUT_MS_V1: u64 = 120_000;
const DEFAULT_VPN_HELPER_TICKET_REPLAY_STORE_CAPACITY: usize = 8_192;
const DEFAULT_VPN_METER_HASH_HEX: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";
/// Maximum byte length of one canonical first-release GAR category.
pub(crate) const GAR_CATEGORY_MAX_BYTES_V1: usize = 64;
const WSS_ENDPOINT_MAX_BYTES_V1: usize = 2_048;

/// Return whether a GAR category is in the canonical first-release form.
pub(crate) fn is_canonical_gar_category_v1(category: &str) -> bool {
    if category.is_empty() || category.len() > GAR_CATEGORY_MAX_BYTES_V1 {
        return false;
    }
    category.split('.').all(|segment| {
        let bytes = segment.as_bytes();
        bytes
            .first()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            && bytes
                .last()
                .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            && bytes.iter().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
            })
    })
}

pub(crate) fn validate_gar_category_v1(field: &str, category: &str) -> Result<(), ConfigError> {
    if is_canonical_gar_category_v1(category) {
        return Ok(());
    }
    Err(ConfigError::Routing(format!(
        "{field} must be 1..={GAR_CATEGORY_MAX_BYTES_V1} bytes of canonical lowercase ASCII dot-separated segments"
    )))
}

fn is_canonical_wss_host_v1(host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    if let Some(ipv6) = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
    {
        return ipv6
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(|address| format!("[{address}]") == host);
    }
    if let Ok(address) = host.parse::<IpAddr>() {
        return matches!(address, IpAddr::V4(_)) && address.to_string() == host;
    }
    if host.len() > 253
        || host != host.to_ascii_lowercase()
        || host.starts_with('.')
        || host.ends_with('.')
        || host
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    })
}

pub(crate) fn validate_wss_endpoint_v1(field: &str, endpoint: &str) -> Result<(), ConfigError> {
    if endpoint.is_empty()
        || endpoint.len() > WSS_ENDPOINT_MAX_BYTES_V1
        || endpoint.trim() != endpoint
        || !endpoint.is_ascii()
        || !endpoint.starts_with("wss://")
        || endpoint.contains(['#', '\\'])
    {
        return Err(ConfigError::Routing(format!(
            "{field} must be an exact canonical wss:// URL of at most {WSS_ENDPOINT_MAX_BYTES_V1} ASCII bytes"
        )));
    }
    let uri = Uri::from_str(endpoint).map_err(|error| {
        ConfigError::Routing(format!("{field} is not a valid wss:// URL: {error}"))
    })?;
    if uri.scheme_str() != Some("wss") {
        return Err(ConfigError::Routing(format!(
            "{field} must use the wss scheme"
        )));
    }
    if uri.query().is_some() {
        return Err(ConfigError::Routing(format!(
            "{field} must not contain a query because adapter URLs are operational metadata"
        )));
    }
    let authority = uri.authority().ok_or_else(|| {
        ConfigError::Routing(format!("{field} must contain a WebSocket authority"))
    })?;
    let port_is_canonical = authority
        .port()
        .is_none_or(|port| port.as_str() == port.as_u16().to_string());
    if authority.as_str().contains(['@', '%'])
        || authority.port_u16() == Some(0)
        || !port_is_canonical
        || !is_canonical_wss_host_v1(authority.host())
    {
        return Err(ConfigError::Routing(format!(
            "{field} must contain a canonical host with no userinfo, escapes, or zero port"
        )));
    }
    Ok(())
}
/// Operating mode for the relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayMode {
    Entry,
    Middle,
    Exit,
}
impl RelayMode {
    /// Returns the lowercase label used in logs/metrics.
    pub fn as_label(self) -> &'static str {
        match self {
            RelayMode::Entry => "entry",
            RelayMode::Middle => "middle",
            RelayMode::Exit => "exit",
        }
    }
}
impl fmt::Display for RelayMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_label())
    }
}
impl From<RelayMode> for SoranetPrivacyModeV1 {
    fn from(mode: RelayMode) -> Self {
        match mode {
            RelayMode::Entry => SoranetPrivacyModeV1::Entry,
            RelayMode::Middle => SoranetPrivacyModeV1::Middle,
            RelayMode::Exit => SoranetPrivacyModeV1::Exit,
        }
    }
}
impl FromStr for RelayMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "entry" => Ok(Self::Entry),
            "middle" => Ok(Self::Middle),
            "exit" => Ok(Self::Exit),
            other => Err(format!("unknown relay mode `{other}`")),
        }
    }
}
impl json::JsonSerialize for RelayMode {
    fn json_serialize(&self, out: &mut String) {
        json::write_json_string(self.as_label(), out);
    }
}
impl json::JsonDeserialize for RelayMode {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let value = parser.parse_string()?;
        RelayMode::from_str(&value).map_err(json::Error::Message)
    }
}
/// TLS configuration for the QUIC endpoint.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize, Default)]
pub struct TlsConfig {
    /// Path to the PEM-encoded certificate chain served by the relay.
    ///
    /// Production runtime construction requires this path and `private_key_path`.
    /// Tests may omit both and use the crate-private test transport constructor.
    pub certificate_path: Option<PathBuf>,
    /// Path to the PEM-encoded private key that matches `certificate_path`.
    pub private_key_path: Option<PathBuf>,
}
impl TlsConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        match (&self.certificate_path, &self.private_key_path) {
            (Some(_), Some(_)) | (None, None) => Ok(()),
            (Some(_), None) => Err(ConfigError::TlsPaths(
                "private key path missing while certificate path set".to_string(),
            )),
            (None, Some(_)) => Err(ConfigError::TlsPaths(
                "certificate path missing while private key path set".to_string(),
            )),
        }
    }
}
fn default_privacy_bucket_secs() -> u64 {
    DEFAULT_PRIVACY_BUCKET_SECS
}
fn default_privacy_min_handshakes() -> u64 {
    DEFAULT_PRIVACY_MIN_HANDSHAKES
}
fn default_privacy_flush_delay_buckets() -> u64 {
    DEFAULT_PRIVACY_FLUSH_DELAY_BUCKETS
}
fn default_privacy_force_flush_buckets() -> u64 {
    DEFAULT_PRIVACY_FORCE_FLUSH_BUCKETS
}
fn default_privacy_max_completed_buckets() -> usize {
    DEFAULT_PRIVACY_MAX_COMPLETED_BUCKETS
}
fn default_privacy_expected_shares() -> u16 {
    DEFAULT_PRIVACY_EXPECTED_SHARES
}
fn default_privacy_event_buffer_capacity() -> usize {
    DEFAULT_PRIVACY_EVENT_BUFFER_CAPACITY
}
/// Configuration for the privacy-preserving telemetry buckets.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct PrivacyTelemetryConfig {
    /// Duration of each privacy bucket in seconds.
    #[norito(default = "default_privacy_bucket_secs")]
    pub bucket_secs: u64,
    /// Minimum completed handshakes required before a bucket is flushed.
    #[norito(default = "default_privacy_min_handshakes")]
    pub min_handshakes: u64,
    /// Buckets to delay before flushing partially-complete buckets.
    #[norito(default = "default_privacy_flush_delay_buckets")]
    pub flush_delay_buckets: u64,
    /// Maximum buckets to wait before forcing a flush even when incomplete.
    #[norito(default = "default_privacy_force_flush_buckets")]
    pub force_flush_buckets: u64,
    /// Maximum completed buckets retained in memory at once.
    #[norito(default = "default_privacy_max_completed_buckets")]
    pub max_completed_buckets: usize,
    /// Expected number of shares contributed by relays for aggregation.
    #[norito(default = "default_privacy_expected_shares")]
    pub expected_shares: u16,
    /// Capacity for the in-memory privacy event buffer.
    #[norito(default = "default_privacy_event_buffer_capacity")]
    pub event_buffer_capacity: usize,
}
impl Default for PrivacyTelemetryConfig {
    fn default() -> Self {
        Self {
            bucket_secs: DEFAULT_PRIVACY_BUCKET_SECS,
            min_handshakes: DEFAULT_PRIVACY_MIN_HANDSHAKES,
            flush_delay_buckets: DEFAULT_PRIVACY_FLUSH_DELAY_BUCKETS,
            force_flush_buckets: DEFAULT_PRIVACY_FORCE_FLUSH_BUCKETS,
            max_completed_buckets: DEFAULT_PRIVACY_MAX_COMPLETED_BUCKETS,
            expected_shares: DEFAULT_PRIVACY_EXPECTED_SHARES,
            event_buffer_capacity: DEFAULT_PRIVACY_EVENT_BUFFER_CAPACITY,
        }
    }
}
impl PrivacyTelemetryConfig {
    pub fn apply_defaults(&mut self) -> Result<(), ConfigError> {
        if self.bucket_secs == 0 {
            return Err(ConfigError::Privacy(
                "privacy.bucket_secs must be greater than zero".to_string(),
            ));
        }
        if self.min_handshakes == 0 {
            return Err(ConfigError::Privacy(
                "privacy.min_handshakes must be greater than zero".to_string(),
            ));
        }
        if self.max_completed_buckets == 0 {
            return Err(ConfigError::Privacy(
                "privacy.max_completed_buckets must be greater than zero".to_string(),
            ));
        }
        if self.max_completed_buckets > PRIVACY_MAX_COMPLETED_BUCKETS_V1 {
            return Err(ConfigError::Privacy(format!(
                "privacy.max_completed_buckets ({}) exceeds the first-release limit of {PRIVACY_MAX_COMPLETED_BUCKETS_V1}",
                self.max_completed_buckets
            )));
        }
        if self.expected_shares == 0 {
            return Err(ConfigError::Privacy(
                "privacy.expected_shares must be greater than zero".to_string(),
            ));
        }
        if self.expected_shares > PRIVACY_MAX_EXPECTED_SHARES_V1 {
            return Err(ConfigError::Privacy(format!(
                "privacy.expected_shares ({}) exceeds the first-release limit of {PRIVACY_MAX_EXPECTED_SHARES_V1}",
                self.expected_shares
            )));
        }
        if self.event_buffer_capacity == 0 {
            self.event_buffer_capacity = DEFAULT_PRIVACY_EVENT_BUFFER_CAPACITY;
        }
        if self.event_buffer_capacity > PRIVACY_EVENT_BUFFER_MAX_CAPACITY_V1 {
            return Err(ConfigError::Privacy(format!(
                "privacy.event_buffer_capacity ({}) exceeds the first-release limit of {PRIVACY_EVENT_BUFFER_MAX_CAPACITY_V1}",
                self.event_buffer_capacity
            )));
        }
        if self.force_flush_buckets == 0 {
            return Err(ConfigError::Privacy(
                "privacy.force_flush_buckets must be greater than zero".to_string(),
            ));
        }
        if self.flush_delay_buckets > PRIVACY_MAX_OPEN_BUCKETS_V1
            || self.force_flush_buckets > PRIVACY_MAX_OPEN_BUCKETS_V1
        {
            return Err(ConfigError::Privacy(format!(
                "privacy flush windows must not exceed the first-release {PRIVACY_MAX_OPEN_BUCKETS_V1}-bucket limit"
            )));
        }
        if self.force_flush_buckets < self.flush_delay_buckets {
            return Err(ConfigError::Privacy(format!(
                "privacy.force_flush_buckets ({}) must be >= privacy.flush_delay_buckets ({})",
                self.force_flush_buckets, self.flush_delay_buckets
            )));
        }
        Ok(())
    }
}
/// Parsed admission token parameters produced from configuration.
#[derive(Debug, Clone)]
pub struct TokenPolicySource {
    /// Verifier used to authenticate admission tokens.
    pub verifier: AdmissionTokenVerifier,
    /// Revoked token identifiers (32-byte digests).
    pub revocations: Vec<[u8; 32]>,
}
const DEFAULT_NORITO_CONNECT_TIMEOUT_MILLIS: u64 = 5_000;
const DEFAULT_NORITO_PADDING_TARGET_MILLIS: u64 = 35;
const DEFAULT_NORITO_ROUTE_REFRESH_SECS: u64 = 5;
fn default_norito_connect_timeout_millis() -> u64 {
    DEFAULT_NORITO_CONNECT_TIMEOUT_MILLIS
}
fn default_norito_padding_target_millis() -> u64 {
    DEFAULT_NORITO_PADDING_TARGET_MILLIS
}
fn default_norito_route_refresh_secs() -> u64 {
    DEFAULT_NORITO_ROUTE_REFRESH_SECS
}
const DEFAULT_KAIGI_CONNECT_TIMEOUT_MILLIS: u64 = 5_000;
const DEFAULT_KAIGI_ROUTE_REFRESH_SECS: u64 = 5;
fn default_kaigi_connect_timeout_millis() -> u64 {
    DEFAULT_KAIGI_CONNECT_TIMEOUT_MILLIS
}
fn default_kaigi_route_refresh_secs() -> u64 {
    DEFAULT_KAIGI_ROUTE_REFRESH_SECS
}
fn default_vpn_cell_size_bytes() -> u16 {
    DEFAULT_VPN_CELL_SIZE_BYTES
}
fn default_vpn_flow_label_bits() -> u8 {
    iroha_data_model::soranet::vpn::VpnFlowLabelV1::MAX_BITS
}
fn default_vpn_pacing_millis() -> u64 {
    DEFAULT_VPN_PACING_MILLIS
}
fn default_vpn_padding_budget_ms() -> u16 {
    DEFAULT_VPN_PADDING_BUDGET_MS
}
fn default_vpn_exit_class() -> String {
    DEFAULT_VPN_EXIT_CLASS.to_string()
}
fn default_vpn_lease_secs() -> u32 {
    DEFAULT_VPN_LEASE_SECS
}
fn default_vpn_dns_push_interval_secs() -> u32 {
    DEFAULT_VPN_DNS_PUSH_INTERVAL_SECS
}
fn default_vpn_usage_voucher_credit_window_bytes() -> u64 {
    DEFAULT_VPN_USAGE_VOUCHER_CREDIT_WINDOW_BYTES
}
fn default_vpn_usage_voucher_max_age_ms() -> u64 {
    DEFAULT_VPN_USAGE_VOUCHER_MAX_AGE_MS
}
fn default_vpn_usage_voucher_setup_timeout_ms() -> u64 {
    DEFAULT_VPN_USAGE_VOUCHER_SETUP_TIMEOUT_MS
}
fn default_vpn_helper_ticket_replay_store_capacity() -> usize {
    DEFAULT_VPN_HELPER_TICKET_REPLAY_STORE_CAPACITY
}
fn default_vpn_helper_ticket_replay_store_path() -> PathBuf {
    PathBuf::from("./storage/soranet/vpn_helper_ticket_replays.norito")
}
fn default_vpn_cover_to_data_per_mille() -> u16 {
    DEFAULT_VPN_COVER_TO_DATA_PER_MILLE
}
fn default_vpn_heartbeat_millis() -> u16 {
    DEFAULT_VPN_HEARTBEAT_MILLIS
}
fn default_vpn_cover_burst_cells() -> u16 {
    DEFAULT_VPN_COVER_BURST_CELLS
}
fn default_vpn_cover_jitter_millis() -> u16 {
    DEFAULT_VPN_COVER_JITTER_MILLIS
}
fn default_vpn_session_meter_label() -> String {
    "vpn.session".to_string()
}
fn default_vpn_byte_meter_label() -> String {
    "vpn.egress.bytes".to_string()
}
fn default_vpn_meter_hash_hex() -> String {
    DEFAULT_VPN_METER_HASH_HEX.to_string()
}
/// Exit routing configuration for the relay's streaming services.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize, Default)]
pub struct ExitRoutingConfig {
    /// Norito streaming configuration exposed to Torii.
    #[norito(default)]
    pub norito_stream: Option<NoritoStreamRoutingConfig>,
    /// Kaigi streaming configuration exposed to Torii.
    #[norito(default)]
    pub kaigi_stream: Option<KaigiStreamRoutingConfig>,
}
impl ExitRoutingConfig {
    pub fn validate(&mut self) -> Result<(), ConfigError> {
        if let Some(route) = self.norito_stream.as_mut() {
            route.apply_defaults();
            validate_wss_endpoint_v1("norito_stream.torii_ws_url", &route.torii_ws_url)?;
            if let Some(category) = route.gar_category_read_only.as_deref() {
                validate_gar_category_v1("norito_stream.gar_category_read_only", category)?;
            }
            if let Some(category) = route.gar_category_authenticated.as_deref() {
                validate_gar_category_v1("norito_stream.gar_category_authenticated", category)?;
            }
        }
        if let Some(route) = self.kaigi_stream.as_mut() {
            route.apply_defaults();
            validate_wss_endpoint_v1("kaigi_stream.hub_ws_url", &route.hub_ws_url)?;
            if let Some(category) = route.gar_category_public.as_deref() {
                validate_gar_category_v1("kaigi_stream.gar_category_public", category)?;
            }
            if let Some(category) = route.gar_category_authenticated.as_deref() {
                validate_gar_category_v1("kaigi_stream.gar_category_authenticated", category)?;
            }
        }
        Ok(())
    }
}
/// Connection settings for the Norito streaming endpoint.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct NoritoStreamRoutingConfig {
    /// Exact TLS WebSocket endpoint (`wss://`) exposed by Torii.
    pub torii_ws_url: String,
    /// Connection timeout when opening a Norito route.
    #[norito(default = "default_norito_connect_timeout_millis")]
    pub connect_timeout_millis: u64,
    /// Target padding delay used when smoothing Norito traffic.
    #[norito(default = "default_norito_padding_target_millis")]
    pub padding_target_millis: u64,
    /// GAR category recorded for read-only access failures.
    #[norito(default)]
    pub gar_category_read_only: Option<String>,
    /// GAR category recorded for authenticated access failures.
    #[norito(default)]
    pub gar_category_authenticated: Option<String>,
    /// Optional on-disk spool directory for deframed Norito payloads.
    #[norito(default)]
    pub spool_dir: Option<PathBuf>,
    /// How often the relay refreshes Norito routes from Torii.
    #[norito(default = "default_norito_route_refresh_secs")]
    pub route_refresh_secs: u64,
}
impl NoritoStreamRoutingConfig {
    fn apply_defaults(&mut self) {
        if self.connect_timeout_millis == 0 {
            self.connect_timeout_millis = default_norito_connect_timeout_millis();
        }
        if self.padding_target_millis == 0 {
            self.padding_target_millis = default_norito_padding_target_millis();
        }
        if self.route_refresh_secs == 0 {
            self.route_refresh_secs = default_norito_route_refresh_secs();
        }
    }
}
/// Connection settings for the Kaigi streaming endpoint.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct KaigiStreamRoutingConfig {
    /// Exact TLS WebSocket endpoint (`wss://`) used for Kaigi streams.
    pub hub_ws_url: String,
    /// Connection timeout when opening a Kaigi route.
    #[norito(default = "default_kaigi_connect_timeout_millis")]
    pub connect_timeout_millis: u64,
    /// GAR category recorded for unauthenticated access failures.
    #[norito(default)]
    pub gar_category_public: Option<String>,
    /// GAR category recorded for authenticated access failures.
    #[norito(default)]
    pub gar_category_authenticated: Option<String>,
    /// Optional on-disk spool directory for Kaigi payloads.
    #[norito(default)]
    pub spool_dir: Option<PathBuf>,
    /// How often the relay refreshes Kaigi routes from Torii.
    #[norito(default = "default_kaigi_route_refresh_secs")]
    pub route_refresh_secs: u64,
}
impl KaigiStreamRoutingConfig {
    fn apply_defaults(&mut self) {
        if self.connect_timeout_millis == 0 {
            self.connect_timeout_millis = default_kaigi_connect_timeout_millis();
        }
        if self.route_refresh_secs == 0 {
            self.route_refresh_secs = default_kaigi_route_refresh_secs();
        }
    }
}
/// VPN overlay configuration (IP-over-SoraNet tunnel).
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct VpnConfig {
    /// Whether the VPN overlay is enabled.
    #[norito(default)]
    pub enabled: bool,
    /// Fixed VPN cell size in bytes.
    #[norito(default = "default_vpn_cell_size_bytes")]
    pub cell_size_bytes: u16,
    /// Number of bits allocated for VPN flow labels.
    #[norito(default = "default_vpn_flow_label_bits")]
    pub flow_label_bits: u8,
    /// Target pacing interval between VPN cells in milliseconds.
    #[norito(default = "default_vpn_pacing_millis")]
    pub pacing_millis: u64,
    /// Padding budget for each VPN cell in milliseconds.
    #[norito(default = "default_vpn_padding_budget_ms")]
    pub padding_budget_ms: u16,
    /// Exit-class label advertised to upstream relays.
    #[norito(default = "default_vpn_exit_class")]
    pub exit_class: String,
    /// Control-plane lease duration (seconds).
    #[norito(default = "default_vpn_lease_secs")]
    pub lease_secs: u32,
    /// Interval for pushing DNS updates to clients (seconds).
    #[norito(default = "default_vpn_dns_push_interval_secs")]
    pub dns_push_interval_secs: u32,
    /// Routes pushed into the VPN client on connect.
    #[norito(default)]
    pub route_push: Vec<String>,
    /// DNS resolver overrides pushed into the VPN client on connect.
    #[norito(default)]
    pub dns_overrides: Vec<String>,
    /// Owner-private file containing the pinned Ed25519 helper-ticket issuer public key as hex.
    #[norito(default)]
    pub helper_ticket_issuer_public_key_path: Option<PathBuf>,
    /// Maximum active helper-ticket consumptions retained durably (65,536 in v1).
    #[norito(default = "default_vpn_helper_ticket_replay_store_capacity")]
    pub helper_ticket_replay_store_capacity: usize,
    /// On-disk path for the mandatory consumed helper-ticket replay ledger.
    #[norito(default = "default_vpn_helper_ticket_replay_store_path")]
    pub helper_ticket_replay_store_path: PathBuf,
    /// Local backend endpoint used to bridge helper-authenticated VPN traffic.
    ///
    /// The endpoint must use `unix:/absolute/path` so filesystem custody and
    /// peer credentials form the local authentication boundary.
    #[norito(default)]
    pub backend_endpoint: Option<String>,
    /// Effective UID required for both the backend process and its Unix socket.
    #[norito(default)]
    pub backend_expected_uid: Option<u32>,
    /// Effective GID required for both the backend process and its Unix socket.
    #[norito(default)]
    pub backend_expected_gid: Option<u32>,
    /// Owner-private file containing the backend bootstrap secret as hex.
    #[norito(default)]
    pub backend_bootstrap_secret_path: Option<PathBuf>,
    /// Existing canonical absolute mode-0700 directory for VPN settlement artifacts.
    #[norito(default)]
    pub receipt_spool_dir: Option<PathBuf>,
    /// Maximum per-direction payload credit a voucher may authorize ahead of observed usage.
    #[norito(default = "default_vpn_usage_voucher_credit_window_bytes")]
    pub usage_voucher_credit_window_bytes: u64,
    /// Maximum voucher age and active-time credit a voucher may authorize ahead of usage.
    #[norito(default = "default_vpn_usage_voucher_max_age_ms")]
    pub usage_voucher_max_age_ms: u64,
    /// Maximum time allowed for authenticated client setup before the initial voucher.
    #[norito(default = "default_vpn_usage_voucher_setup_timeout_ms")]
    pub usage_voucher_setup_timeout_ms: u64,
    /// Cover traffic generation parameters.
    #[norito(default)]
    pub cover: VpnCoverTrafficConfig,
    /// Billing/telemetry parameters for VPN sessions and bytes.
    #[norito(default)]
    pub billing: VpnBillingConfig,
}
impl Default for VpnConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            cell_size_bytes: default_vpn_cell_size_bytes(),
            flow_label_bits: default_vpn_flow_label_bits(),
            pacing_millis: default_vpn_pacing_millis(),
            padding_budget_ms: default_vpn_padding_budget_ms(),
            exit_class: default_vpn_exit_class(),
            lease_secs: default_vpn_lease_secs(),
            dns_push_interval_secs: default_vpn_dns_push_interval_secs(),
            route_push: Vec::new(),
            dns_overrides: Vec::new(),
            helper_ticket_issuer_public_key_path: None,
            helper_ticket_replay_store_capacity: default_vpn_helper_ticket_replay_store_capacity(),
            helper_ticket_replay_store_path: default_vpn_helper_ticket_replay_store_path(),
            backend_endpoint: None,
            backend_expected_uid: None,
            backend_expected_gid: None,
            backend_bootstrap_secret_path: None,
            receipt_spool_dir: None,
            usage_voucher_credit_window_bytes: default_vpn_usage_voucher_credit_window_bytes(),
            usage_voucher_max_age_ms: default_vpn_usage_voucher_max_age_ms(),
            usage_voucher_setup_timeout_ms: default_vpn_usage_voucher_setup_timeout_ms(),
            cover: VpnCoverTrafficConfig::default(),
            billing: VpnBillingConfig::default(),
        }
    }
}
impl VpnConfig {
    fn apply_defaults(&mut self) {
        if self.cell_size_bytes == 0 {
            self.cell_size_bytes = default_vpn_cell_size_bytes();
        }
        if self.pacing_millis == 0 {
            self.pacing_millis = default_vpn_pacing_millis();
        }
        if self.padding_budget_ms == 0 {
            self.padding_budget_ms = default_vpn_padding_budget_ms();
        }
        if self.lease_secs == 0 {
            self.lease_secs = default_vpn_lease_secs();
        }
        if self.dns_push_interval_secs == 0 {
            self.dns_push_interval_secs = default_vpn_dns_push_interval_secs();
        }
        if self.usage_voucher_credit_window_bytes == 0 {
            self.usage_voucher_credit_window_bytes =
                default_vpn_usage_voucher_credit_window_bytes();
        }
        if self.usage_voucher_max_age_ms == 0 {
            self.usage_voucher_max_age_ms = default_vpn_usage_voucher_max_age_ms();
        }
        if self.usage_voucher_setup_timeout_ms == 0 {
            self.usage_voucher_setup_timeout_ms = default_vpn_usage_voucher_setup_timeout_ms();
        }
        if self.helper_ticket_replay_store_capacity == 0 {
            self.helper_ticket_replay_store_capacity =
                default_vpn_helper_ticket_replay_store_capacity();
        }
        if self.helper_ticket_replay_store_path.as_os_str().is_empty() {
            self.helper_ticket_replay_store_path = default_vpn_helper_ticket_replay_store_path();
        }
        self.cover.apply_defaults();
        self.billing.apply_defaults();
    }
    pub fn validate(&mut self) -> Result<(), ConfigError> {
        self.apply_defaults();
        self.cover.validate()?;
        self.billing.validate()?;
        validate_config_list_len("vpn.route_push", self.route_push.len())
            .map_err(ConfigError::Vpn)?;
        validate_config_list_len("vpn.dns_overrides", self.dns_overrides.len())
            .map_err(ConfigError::Vpn)?;
        if self.helper_ticket_replay_store_capacity > REPLAY_LEDGER_MAX_ENTRIES_V1 {
            return Err(ConfigError::Vpn(format!(
                "vpn.helper_ticket_replay_store_capacity must not exceed the first-release limit of {REPLAY_LEDGER_MAX_ENTRIES_V1}"
            )));
        }
        if self.flow_label_bits != 24 {
            return Err(ConfigError::Vpn(
                "vpn.flow_label_bits must be 24 for the v1 helper/relay flow-label derivation"
                    .to_string(),
            ));
        }
        if !(VPN_USAGE_VOUCHER_MIN_AGE_MS_V1..=VPN_USAGE_VOUCHER_MAX_AGE_MS_V1)
            .contains(&self.usage_voucher_max_age_ms)
        {
            return Err(ConfigError::Vpn(format!(
                "vpn.usage_voucher_max_age_ms must be between {VPN_USAGE_VOUCHER_MIN_AGE_MS_V1} and {VPN_USAGE_VOUCHER_MAX_AGE_MS_V1} milliseconds"
            )));
        }
        if !(VPN_USAGE_VOUCHER_MIN_CREDIT_WINDOW_BYTES_V1
            ..=VPN_USAGE_VOUCHER_MAX_CREDIT_WINDOW_BYTES_V1)
            .contains(&self.usage_voucher_credit_window_bytes)
        {
            return Err(ConfigError::Vpn(format!(
                "vpn.usage_voucher_credit_window_bytes must be between {VPN_USAGE_VOUCHER_MIN_CREDIT_WINDOW_BYTES_V1} and {VPN_USAGE_VOUCHER_MAX_CREDIT_WINDOW_BYTES_V1} bytes"
            )));
        }
        if self.usage_voucher_setup_timeout_ms < self.usage_voucher_max_age_ms
            || self.usage_voucher_setup_timeout_ms > VPN_USAGE_VOUCHER_MAX_SETUP_TIMEOUT_MS_V1
        {
            return Err(ConfigError::Vpn(format!(
                "vpn.usage_voucher_setup_timeout_ms must be at least usage_voucher_max_age_ms and at most {VPN_USAGE_VOUCHER_MAX_SETUP_TIMEOUT_MS_V1} milliseconds"
            )));
        }
        if !self.enabled {
            return Ok(());
        }
        if self.cell_size_bytes == 0 || usize::from(self.cell_size_bytes) != VPN_CELL_LEN {
            return Err(ConfigError::Vpn(format!(
                "vpn.cell_size_bytes must equal the pinned cell length ({VPN_CELL_LEN} bytes)"
            )));
        }
        if self.pacing_millis == 0 {
            return Err(ConfigError::Vpn(
                "vpn.pacing_millis must be non-zero".to_string(),
            ));
        }
        if self.pacing_millis > u64::from(u16::MAX) {
            return Err(ConfigError::Vpn(
                "vpn.pacing_millis must fit into a u16".to_string(),
            ));
        }
        if self.padding_budget_ms == 0 {
            return Err(ConfigError::Vpn(
                "vpn.padding_budget_ms must be non-zero".to_string(),
            ));
        }
        let routes = self.parse_route_push()?;
        let dns_overrides = self.parse_dns_overrides()?;
        self.require_runtime_available()?;
        self.receipt_spool_dir = self.parse_receipt_spool_dir()?;
        if self
            .helper_ticket_issuer_public_key_path
            .as_ref()
            .is_none_or(|path| path.as_os_str().is_empty())
        {
            return Err(ConfigError::Vpn(
                "vpn.helper_ticket_issuer_public_key_path must be set when vpn.enabled is true"
                    .to_string(),
            ));
        }
        if self.helper_ticket_replay_store_capacity == 0 {
            return Err(ConfigError::Vpn(
                "vpn.helper_ticket_replay_store_capacity must be greater than zero".to_string(),
            ));
        }
        if self.helper_ticket_replay_store_path.as_os_str().is_empty() {
            return Err(ConfigError::Vpn(
                "vpn.helper_ticket_replay_store_path must not be empty".to_string(),
            ));
        }
        if self.backend_expected_uid.is_none() {
            return Err(ConfigError::Vpn(
                "vpn.backend_expected_uid must explicitly pin the backend process when vpn.enabled is true"
                    .to_owned(),
            ));
        }
        if self.backend_expected_gid.is_none() {
            return Err(ConfigError::Vpn(
                "vpn.backend_expected_gid must explicitly pin the backend process when vpn.enabled is true"
                    .to_owned(),
            ));
        }
        let backend_endpoint = self.parse_backend_endpoint()?;
        if self
            .backend_bootstrap_secret_path
            .as_ref()
            .is_none_or(|path| path.as_os_str().is_empty())
        {
            return Err(ConfigError::Vpn(
                "vpn.backend_bootstrap_secret_path must be set when vpn.enabled is true"
                    .to_string(),
            ));
        }
        self.exit_class = self.exit_class.trim().to_owned();
        if let Err(error) = VpnExitClassV1::try_from_label(&self.exit_class) {
            return Err(ConfigError::Vpn(format!(
                "vpn.exit_class must be standard|low-latency|high-security: {error}"
            )));
        }
        self.route_push = routes.into_iter().map(|route| route.cidr.clone()).collect();
        self.dns_overrides = dns_overrides;
        self.backend_endpoint = backend_endpoint;
        if self.receipt_spool_dir.is_none() {
            return Err(ConfigError::Vpn(
                "vpn.receipt_spool_dir must be set to a secure durable directory when vpn.enabled is true"
                    .to_owned(),
            ));
        }
        Ok(())
    }
    /// Return the configured meter hash as raw bytes.
    pub fn try_meter_hash_bytes(&self) -> Result<[u8; 32], ConfigError> {
        let decoded = hex::decode(&self.billing.meter_hash_hex).map_err(|err| {
            ConfigError::Vpn(format!(
                "vpn.billing.meter_hash_hex must be valid hex: {err}"
            ))
        })?;
        if decoded.len() != 32 {
            return Err(ConfigError::Vpn(
                "vpn.billing.meter_hash_hex must decode to 32 bytes".to_string(),
            ));
        }
        let mut meter_hash = [0u8; 32];
        meter_hash.copy_from_slice(&decoded);
        Ok(meter_hash)
    }
    /// Refuse an enabled VPN when the host cannot authenticate the backend.
    pub fn require_runtime_available(&self) -> Result<(), ConfigError> {
        if self.enabled && !vpn_runtime_available() {
            return Err(ConfigError::Vpn(
                "vpn.enabled requires Unix socket peer UID and GID authentication".to_string(),
            ));
        }
        Ok(())
    }
    pub(crate) fn parse_route_push(&self) -> Result<Vec<VpnRouteV1>, ConfigError> {
        let mut parsed = Vec::with_capacity(self.route_push.len());
        let mut seen = BTreeSet::new();
        for (index, route) in self.route_push.iter().enumerate() {
            let trimmed = route.trim();
            if trimmed.is_empty() {
                return Err(ConfigError::Vpn(
                    "vpn.route_push entries must not be empty".to_string(),
                ));
            }
            let (addr_str, prefix_str) = trimmed.split_once('/').ok_or_else(|| {
                ConfigError::Vpn(
                    "vpn.route_push entries must be CIDR strings (e.g. 10.0.0.0/24)".to_string(),
                )
            })?;
            let addr = addr_str.parse::<std::net::IpAddr>().map_err(|err| {
                ConfigError::Vpn(format!("vpn.route_push CIDR address is invalid: {err}"))
            })?;
            let prefix: u8 = prefix_str.parse().map_err(|err| {
                ConfigError::Vpn(format!(
                    "vpn.route_push CIDR prefix `{prefix_str}` is invalid: {err}"
                ))
            })?;
            let max_prefix = match addr {
                std::net::IpAddr::V4(_) => 32,
                std::net::IpAddr::V6(_) => 128,
            };
            if prefix > max_prefix {
                return Err(ConfigError::Vpn(format!(
                    "vpn.route_push CIDR prefix `{prefix}` exceeds maximum {max_prefix} for `{addr}`"
                )));
            }
            let network = match addr {
                IpAddr::V4(addr) => {
                    let mask = if prefix == 0 {
                        0
                    } else {
                        u32::MAX << (32 - prefix)
                    };
                    IpAddr::V4((u32::from(addr) & mask).into())
                }
                IpAddr::V6(addr) => {
                    let mask = if prefix == 0 {
                        0
                    } else {
                        u128::MAX << (128 - prefix)
                    };
                    IpAddr::V6((u128::from(addr) & mask).into())
                }
            };
            if addr != network {
                return Err(ConfigError::Vpn(format!(
                    "vpn.route_push[{index}] must clear all host bits; canonical network prefix is {network}/{prefix}"
                )));
            }
            if !seen.insert((network, prefix)) {
                return Err(ConfigError::Vpn(
                    "vpn.route_push must not contain semantically duplicate entries".to_string(),
                ));
            }
            parsed.push(VpnRouteV1 {
                cidr: format!("{addr}/{prefix}"),
                via: None,
                metric: None,
            });
        }
        Ok(parsed)
    }
    pub(crate) fn parse_dns_overrides(&self) -> Result<Vec<String>, ConfigError> {
        let mut parsed = Vec::with_capacity(self.dns_overrides.len());
        let mut seen = BTreeSet::new();
        for (index, dns) in self.dns_overrides.iter().enumerate() {
            let trimmed = dns.trim();
            if trimmed.is_empty() {
                return Err(ConfigError::Vpn(
                    "vpn.dns_overrides entries must not be empty".to_string(),
                ));
            }
            let addr = trimmed.parse::<std::net::IpAddr>().map_err(|err| {
                ConfigError::Vpn(format!(
                    "vpn.dns_overrides entry `{trimmed}` is not a valid IP address: {err}"
                ))
            })?;
            let normalized = match addr {
                IpAddr::V6(addr) => addr.to_ipv4_mapped().map_or(IpAddr::V6(addr), IpAddr::V4),
                IpAddr::V4(_) => addr,
            };
            let limited_broadcast =
                matches!(normalized, IpAddr::V4(addr) if addr == std::net::Ipv4Addr::BROADCAST);
            if normalized.is_unspecified() || normalized.is_multicast() || limited_broadcast {
                return Err(ConfigError::Vpn(format!(
                    "vpn.dns_overrides[{index}] must be a unicast IP address"
                )));
            }
            if !seen.insert(normalized) {
                return Err(ConfigError::Vpn(
                    "vpn.dns_overrides must not contain semantically duplicate entries".to_string(),
                ));
            }
            parsed.push(addr.to_string());
        }
        Ok(parsed)
    }
    pub(crate) fn parse_backend_endpoint(&self) -> Result<Option<String>, ConfigError> {
        let trimmed = self
            .backend_endpoint
            .as_deref()
            .map(str::trim)
            .filter(|endpoint| !endpoint.is_empty())
            .unwrap_or(DEFAULT_VPN_BACKEND_ENDPOINT);
        let mut endpoint = parse_vpn_backend_endpoint(trimmed)?;
        if self.enabled {
            let expected_uid = self.backend_expected_uid.ok_or_else(|| {
                ConfigError::Vpn(
                    "vpn.backend_expected_uid must be set before validating backend_endpoint"
                        .to_owned(),
                )
            })?;
            endpoint.path =
                trusted_vpn_backend_socket_path(&endpoint.path, expected_uid).map_err(|error| {
                    ConfigError::Vpn(format!(
                        "vpn.backend_endpoint `{}` does not have trusted Unix custody: {error}",
                        endpoint.path.display()
                    ))
                })?;
        }
        Ok(Some(endpoint.to_string()))
    }
    pub(crate) fn parse_receipt_spool_dir(&self) -> Result<Option<PathBuf>, ConfigError> {
        let Some(path) = self
            .receipt_spool_dir
            .as_ref()
            .filter(|path| !path.as_os_str().is_empty())
        else {
            return Ok(None);
        };
        trusted_private_directory_path(path, "VPN receipt spool directory")
            .map(Some)
            .map_err(|error| {
                ConfigError::Vpn(format!(
                    "vpn.receipt_spool_dir `{}` is not secure: {error}",
                    path.display()
                ))
            })
    }
    pub fn try_helper_ticket_issuer_public_key(&self) -> Result<Option<PublicKey>, ConfigError> {
        let Some(path) = self.helper_ticket_issuer_public_key_path.as_ref() else {
            return Ok(None);
        };
        let bytes = read_vpn_shared_secret(path, "VPN helper-ticket issuer public key")?;
        PublicKey::from_bytes(Algorithm::Ed25519, &bytes)
            .map(Some)
            .map_err(|error| {
                ConfigError::Vpn(format!(
                    "VPN helper-ticket issuer public key must be canonical Ed25519: {error}"
                ))
            })
    }
    pub fn try_backend_endpoint(&self) -> Result<Option<VpnBackendEndpoint>, ConfigError> {
        self.parse_backend_endpoint()?
            .as_deref()
            .map(parse_vpn_backend_endpoint)
            .transpose()
    }
    pub fn backend_endpoint(&self) -> Option<VpnBackendEndpoint> {
        self.try_backend_endpoint()
            .expect("validated vpn.backend_endpoint to parse")
    }
    /// Return the explicitly pinned backend process UID and GID.
    pub const fn backend_expected_peer_ids(&self) -> Option<(u32, u32)> {
        match (self.backend_expected_uid, self.backend_expected_gid) {
            (Some(uid), Some(gid)) => Some((uid, gid)),
            _ => None,
        }
    }
    pub fn try_backend_bootstrap_secret_bytes(&self) -> Result<Option<[u8; 32]>, ConfigError> {
        let Some(path) = self.backend_bootstrap_secret_path.as_ref() else {
            return Ok(None);
        };
        read_vpn_shared_secret(path, "VPN backend bootstrap secret").map(Some)
    }
}
fn read_vpn_shared_secret(path: &Path, artifact: &str) -> Result<[u8; 32], ConfigError> {
    let raw =
        read_bounded_private_regular_file(path, VPN_SHARED_SECRET_FILE_MAX_BYTES_V1, artifact)
            .map_err(|error| {
                ConfigError::Vpn(format!(
                    "failed to read {artifact} at {}: {error}",
                    path.display()
                ))
            })?;
    decode_vpn_shared_secret(raw, artifact)
}
fn decode_vpn_shared_secret(
    mut raw: PrivateFileBytes,
    artifact: &str,
) -> Result<[u8; 32], ConfigError> {
    let mut bytes = [0u8; 32];
    let decoded = (|| {
        if raw.len() != 64
            || !raw
                .iter()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(ConfigError::Vpn(format!(
                "{artifact} must contain exactly 64 lowercase hexadecimal bytes with no newline"
            )));
        }
        hex::decode_to_slice(&raw, &mut bytes)
            .map_err(|error| ConfigError::Vpn(format!("{artifact} must be valid hex: {error}")))?;
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(ConfigError::Vpn(format!(
                "{artifact} must not be the all-zero key"
            )));
        }
        Ok(())
    })();
    raw.clear();
    match decoded {
        Ok(()) => {
            let result = bytes;
            zeroize::Zeroize::zeroize(&mut bytes);
            Ok(result)
        }
        Err(error) => {
            zeroize::Zeroize::zeroize(&mut bytes);
            Err(error)
        }
    }
}
/// Parsed local VPN backend endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpnBackendEndpoint {
    path: PathBuf,
}
impl VpnBackendEndpoint {
    /// Returns the absolute path of the permissioned Unix-domain socket.
    pub fn path(&self) -> &Path {
        &self.path
    }
}
impl fmt::Display for VpnBackendEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unix:{}", self.path.display())
    }
}
fn parse_vpn_backend_endpoint(endpoint: &str) -> Result<VpnBackendEndpoint, ConfigError> {
    if let Some(path) = endpoint.strip_prefix("unix:") {
        let path = path.trim();
        if path.is_empty() || !path.starts_with('/') {
            return Err(ConfigError::Vpn(
                "vpn.backend_endpoint unix endpoints must use unix:/absolute/path".to_string(),
            ));
        }
        return Ok(VpnBackendEndpoint {
            path: PathBuf::from(path),
        });
    }
    Err(ConfigError::Vpn(
        "vpn.backend_endpoint must use unix:/absolute/path; TCP is not an authenticated local peer boundary"
            .to_string(),
    ))
}
/// Billing/telemetry settings for VPN sessions.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct VpnBillingConfig {
    /// Whether billing/telemetry emission is enabled.
    #[norito(default)]
    pub enabled: bool,
    /// Meter label used for per-session accounting.
    #[norito(default = "default_vpn_session_meter_label")]
    pub session_meter_label: String,
    /// Meter label used for byte-level accounting.
    #[norito(default = "default_vpn_byte_meter_label")]
    pub byte_meter_label: String,
    /// Hex-encoded 32-byte meter hash expected by the accounting backend.
    #[norito(default = "default_vpn_meter_hash_hex")]
    pub meter_hash_hex: String,
}
impl VpnBillingConfig {
    fn apply_defaults(&mut self) {
        if self.session_meter_label.trim().is_empty() {
            self.session_meter_label = default_vpn_session_meter_label();
        } else {
            self.session_meter_label = self.session_meter_label.trim().to_owned();
        }
        if self.byte_meter_label.trim().is_empty() {
            self.byte_meter_label = default_vpn_byte_meter_label();
        } else {
            self.byte_meter_label = self.byte_meter_label.trim().to_owned();
        }
        if self.meter_hash_hex.trim().is_empty() {
            self.meter_hash_hex = default_vpn_meter_hash_hex();
        } else {
            self.meter_hash_hex = self.meter_hash_hex.trim().to_owned();
        }
    }
    fn validate(&mut self) -> Result<(), ConfigError> {
        self.apply_defaults();
        if self.meter_hash_hex.len() != 64
            || hex::decode(&self.meter_hash_hex)
                .map(|bytes| bytes.len())
                .unwrap_or(0)
                != 32
        {
            return Err(ConfigError::Vpn(
                "vpn.billing.meter_hash_hex must be a 64-character hex-encoded 32-byte hash"
                    .to_string(),
            ));
        }
        Ok(())
    }
}
impl Default for VpnBillingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            session_meter_label: default_vpn_session_meter_label(),
            byte_meter_label: default_vpn_byte_meter_label(),
            meter_hash_hex: default_vpn_meter_hash_hex(),
        }
    }
}
/// Cover-traffic configuration for the VPN overlay.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize, Default)]
pub struct VpnCoverTrafficConfig {
    /// Whether to emit cover traffic alongside user data.
    #[norito(default)]
    pub enabled: bool,
    /// Ratio of cover cells to data cells, expressed in permille.
    #[norito(default = "default_vpn_cover_to_data_per_mille")]
    pub cover_to_data_per_mille: u16,
    /// Heartbeat cadence for cover streams in milliseconds.
    #[norito(default = "default_vpn_heartbeat_millis")]
    pub heartbeat_ms: u16,
    /// Maximum burst of consecutive cover cells permitted.
    #[norito(default = "default_vpn_cover_burst_cells")]
    pub max_cover_burst: u16,
    /// Maximum jitter applied to cover heartbeats in milliseconds.
    #[norito(default = "default_vpn_cover_jitter_millis")]
    pub max_jitter_millis: u16,
}
impl VpnCoverTrafficConfig {
    fn apply_defaults(&mut self) {
        if self.cover_to_data_per_mille == 0 && !self.enabled {
            self.cover_to_data_per_mille = default_vpn_cover_to_data_per_mille();
        }
        if self.heartbeat_ms == 0 {
            self.heartbeat_ms = default_vpn_heartbeat_millis();
        }
        if self.max_cover_burst == 0 {
            self.max_cover_burst = default_vpn_cover_burst_cells();
        }
        if self.max_jitter_millis == 0 {
            self.max_jitter_millis = default_vpn_cover_jitter_millis();
        }
    }
    fn validate(&self) -> Result<(), ConfigError> {
        if self.heartbeat_ms == 0 || self.max_cover_burst == 0 {
            return Err(ConfigError::Vpn(
                "vpn.cover.heartbeat_ms and vpn.cover.max_cover_burst must be non-zero".to_string(),
            ));
        }
        if self.max_cover_burst > VPN_MAX_COVER_BURST_CELLS_V1 {
            return Err(ConfigError::Vpn(format!(
                "vpn.cover.max_cover_burst must not exceed {VPN_MAX_COVER_BURST_CELLS_V1}"
            )));
        }
        if self.cover_to_data_per_mille > 1_000 {
            return Err(ConfigError::Vpn(
                "vpn.cover.cover_to_data_per_mille must be between 0 and 1000".to_string(),
            ));
        }
        if u64::from(self.max_jitter_millis) > u64::from(self.heartbeat_ms) {
            return Err(ConfigError::Vpn(
                "vpn.cover.max_jitter_millis must not exceed vpn.cover.heartbeat_ms".to_string(),
            ));
        }
        Ok(())
    }
}
/// Whether the host supports the relay's Unix peer-credential transport.
pub const fn vpn_runtime_available() -> bool {
    cfg!(unix)
}
/// Proof-of-work policy.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
pub struct PowConfig {
    /// Baseline difficulty (shifted into the PoW challenge).
    #[norito(default = "PowConfig::default_difficulty")]
    pub difficulty: u32,
    /// Maximum clock skew accepted when verifying PoW tickets.
    #[norito(default)]
    pub max_future_skew_secs: u64,
    /// Minimum time-to-live accepted for PoW tickets.
    #[norito(default)]
    pub min_ticket_ttl_secs: u64,
    /// Capacity of the persistent replay store for spent tickets (at most 65,536 in v1).
    #[norito(default = "PowConfig::default_revocation_store_capacity")]
    pub revocation_store_capacity: u64,
    /// TTL (seconds) for PoW ticket revocations.
    #[norito(default = "PowConfig::default_revocation_store_ttl")]
    pub revocation_store_ttl_secs: u64,
    /// On-disk path where revocations are persisted.
    #[norito(default = "PowConfig::default_revocation_store_path")]
    pub revocation_store_path: PathBuf,
    /// Optional ML-DSA-44 key used for signed Argon2 ticket envelopes.
    #[norito(default)]
    pub signed_ticket_public_key_hex: Option<String>,
    /// Global rate limits applied to handshake traffic.
    #[norito(default)]
    pub quotas: QuotaConfig,
    /// Mode-specific quota overrides (entry/middle/exit).
    #[norito(default)]
    pub quotas_per_mode: Option<HopQuotaOverrides>,
    /// Slowloris mitigation thresholds applied to client hellos.
    #[norito(default)]
    pub slowloris: SlowlorisConfig,
    /// Argon2 puzzle applied to every inbound connection without a signed admission credential.
    #[norito(default)]
    pub puzzle: PuzzleConfig,
    /// Optional signed token authentication layer.
    #[norito(default)]
    pub token: Option<TokenConfig>,
    /// Emergency throttle applied when the relay is degraded.
    #[norito(default)]
    pub emergency: Option<EmergencyThrottleConfig>,
}
impl Default for PowConfig {
    fn default() -> Self {
        Self {
            difficulty: u32::from(puzzle::DEFAULT_DIFFICULTY),
            max_future_skew_secs: 300,
            min_ticket_ttl_secs: 30,
            revocation_store_capacity: Self::default_revocation_store_capacity(),
            revocation_store_ttl_secs: Self::default_revocation_store_ttl(),
            revocation_store_path: Self::default_revocation_store_path(),
            signed_ticket_public_key_hex: None,
            quotas: QuotaConfig::default(),
            quotas_per_mode: None,
            slowloris: SlowlorisConfig::default(),
            puzzle: PuzzleConfig::default(),
            token: None,
            emergency: None,
        }
    }
}
impl PowConfig {
    const fn default_difficulty() -> u32 {
        puzzle::DEFAULT_DIFFICULTY as u32
    }
    const fn default_revocation_store_capacity() -> u64 {
        8_192
    }
    const fn default_revocation_store_ttl() -> u64 {
        900
    }
    fn default_revocation_store_path() -> PathBuf {
        PathBuf::from("./storage/soranet/ticket_revocations.norito")
    }
    pub fn apply_defaults(&mut self) -> Result<(), ConfigError> {
        if self.difficulty == 0 {
            return Err(ConfigError::Puzzle(
                "pow.difficulty must be greater than zero under the first-release admission policy"
                    .to_owned(),
            ));
        }
        if self.difficulty > u32::from(puzzle::MAX_DIFFICULTY) {
            return Err(ConfigError::Puzzle(format!(
                "pow.difficulty must not exceed {}",
                puzzle::MAX_DIFFICULTY
            )));
        }
        if self.max_future_skew_secs == 0 {
            self.max_future_skew_secs = 300;
        }
        if self.min_ticket_ttl_secs == 0 {
            self.min_ticket_ttl_secs = 30;
        }
        if self.revocation_store_capacity == 0 {
            self.revocation_store_capacity = Self::default_revocation_store_capacity();
        }
        if self.revocation_store_capacity
            > u64::try_from(pow::TICKET_REVOCATION_STORE_MAX_ENTRIES_V1)
                .expect("fixed first-release revocation limit fits u64")
        {
            return Err(ConfigError::TicketReplayStore(format!(
                "pow.revocation_store_capacity must not exceed the first-release limit of {}",
                pow::TICKET_REVOCATION_STORE_MAX_ENTRIES_V1
            )));
        }
        if self.revocation_store_ttl_secs == 0 {
            self.revocation_store_ttl_secs = Self::default_revocation_store_ttl();
        }
        if self.revocation_store_path.as_os_str().is_empty() {
            self.revocation_store_path = Self::default_revocation_store_path();
        }
        self.quotas.apply_defaults();
        self.quotas.validate_named("quotas")?;
        if let Some(overrides) = self.quotas_per_mode.as_mut() {
            overrides.apply_defaults();
            overrides.validate()?;
        }
        self.slowloris.apply_defaults();
        self.puzzle.apply_defaults();
        self.puzzle.validate()?;
        let _ = self.signed_ticket_public_key()?;
        if let Some(token) = self.token.as_mut() {
            token.apply_defaults();
            token.validate()?;
        }
        if let Some(emergency) = self.emergency.as_mut() {
            emergency.apply_defaults()?;
        }
        let _ = self.puzzle_parameters()?;
        Ok(())
    }
    /// Build the mandatory Argon2 puzzle parameters from config.
    pub fn puzzle_parameters(&self) -> Result<puzzle::Parameters, ConfigError> {
        let difficulty = u8::try_from(self.difficulty).map_err(|_| {
            ConfigError::Puzzle(format!(
                "pow.difficulty {} exceeds the u8 representation",
                self.difficulty
            ))
        })?;
        self.puzzle.parameters(
            difficulty,
            Duration::from_secs(self.max_future_skew_secs),
            Duration::from_secs(self.min_ticket_ttl_secs),
        )
    }
    /// Build the admission token verifier if configured.
    pub fn token_policy(&self) -> Result<Option<TokenPolicySource>, ConfigError> {
        match &self.token {
            Some(cfg) => cfg.build_policy(),
            None => Ok(None),
        }
    }
    pub fn quotas_for_mode(&self, mode: RelayMode) -> QuotaConfig {
        let mut effective = if let Some(overrides) = &self.quotas_per_mode {
            overrides
                .for_mode(mode)
                .unwrap_or_else(|| self.quotas.clone())
        } else {
            self.quotas.clone()
        };
        effective.apply_defaults();
        effective
    }
    /// Decode and validate the optional ML-DSA-44 signed-puzzle verifier key.
    pub fn signed_ticket_public_key(&self) -> Result<Option<Vec<u8>>, ConfigError> {
        let Some(encoded) = self.signed_ticket_public_key_hex.as_deref() else {
            return Ok(None);
        };
        let public_key = hex::decode(encoded).map_err(|kind| ConfigError::Hex {
            field: "pow.signed_ticket_public_key_hex".to_owned(),
            kind,
        })?;
        if hex::encode(&public_key) != encoded {
            return Err(ConfigError::Puzzle(
                "pow.signed_ticket_public_key_hex must use canonical lowercase hex".to_owned(),
            ));
        }
        MlDsaSuite::MlDsa44
            .validate_public_key(&public_key)
            .map_err(|error| {
                ConfigError::Puzzle(format!(
                    "pow.signed_ticket_public_key_hex is not a valid ML-DSA-44 key: {error}"
                ))
            })?;
        Ok(Some(public_key))
    }
    pub fn emergency_throttle(&self) -> Option<&EmergencyThrottleConfig> {
        self.emergency.as_ref()
    }
}
/// Argon2 puzzle configuration applied to inbound handshakes.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
pub struct PuzzleConfig {
    /// Memory cost (KiB) for the Argon2 puzzle.
    #[norito(default = "PuzzleConfig::default_memory_kib")]
    pub memory_kib: u32,
    /// Time cost for the Argon2 puzzle.
    #[norito(default = "PuzzleConfig::default_time_cost")]
    pub time_cost: u32,
    /// Number of Argon2 lanes to use when verifying.
    #[norito(default = "PuzzleConfig::default_lanes")]
    pub lanes: u32,
}
impl Default for PuzzleConfig {
    fn default() -> Self {
        Self {
            memory_kib: Self::default_memory_kib(),
            time_cost: Self::default_time_cost(),
            lanes: Self::default_lanes(),
        }
    }
}
impl PuzzleConfig {
    const fn default_memory_kib() -> u32 {
        64 * 1024
    }
    const fn default_time_cost() -> u32 {
        2
    }
    const fn default_lanes() -> u32 {
        1
    }
    fn apply_defaults(&mut self) {
        if self.memory_kib == 0 {
            self.memory_kib = Self::default_memory_kib();
        }
        if self.time_cost == 0 {
            self.time_cost = Self::default_time_cost();
        }
        if self.lanes == 0 {
            self.lanes = Self::default_lanes();
        }
    }
    fn validate(&self) -> Result<(), ConfigError> {
        if self.memory_kib < 4096 {
            return Err(ConfigError::Puzzle(
                "pow.puzzle.memory_kib must be at least 4096".to_string(),
            ));
        }
        if self.time_cost == 0 {
            return Err(ConfigError::Puzzle(
                "pow.puzzle.time_cost must be greater than zero".to_string(),
            ));
        }
        if !(1..=16).contains(&self.lanes) {
            return Err(ConfigError::Puzzle(
                "pow.puzzle.lanes must be between 1 and 16".to_string(),
            ));
        }
        Ok(())
    }
    fn parameters(
        &self,
        difficulty: u8,
        max_future_skew: Duration,
        min_ticket_ttl: Duration,
    ) -> Result<puzzle::Parameters, ConfigError> {
        let memory = NonZeroU32::new(self.memory_kib).ok_or_else(|| {
            ConfigError::Puzzle("pow.puzzle.memory_kib must be non-zero".to_string())
        })?;
        let time = NonZeroU32::new(self.time_cost).ok_or_else(|| {
            ConfigError::Puzzle("pow.puzzle.time_cost must be non-zero".to_string())
        })?;
        let lanes = NonZeroU32::new(self.lanes)
            .ok_or_else(|| ConfigError::Puzzle("pow.puzzle.lanes must be non-zero".to_string()))?;
        puzzle::Parameters::try_new(
            memory,
            time,
            lanes,
            difficulty,
            max_future_skew,
            min_ticket_ttl,
        )
        .map_err(|err| ConfigError::Puzzle(format!("invalid pow.puzzle timing parameters: {err}")))
    }
}
/// Admission token configuration for bypassing puzzles.
#[derive(Debug, Clone, Default, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct TokenConfig {
    /// Whether signed admission tokens are accepted.
    #[norito(default)]
    pub enabled: bool,
    /// Hex-encoded verifier key for validating admission tokens.
    #[norito(default)]
    pub issuer_public_key_hex: Option<String>,
    /// Maximum TTL for admission tokens accepted by the relay.
    #[norito(default = "TokenConfig::default_max_ttl_secs")]
    pub max_ttl_secs: u64,
    /// Allowed clock skew when validating token timestamps.
    #[norito(default = "TokenConfig::default_clock_skew_secs")]
    pub clock_skew_secs: u64,
    /// Capacity of the replay filter used to reject reused tokens (at most 65,536 in v1).
    #[norito(default = "TokenConfig::default_replay_store_capacity")]
    pub replay_store_capacity: usize,
    /// On-disk path for the mandatory consumed-token replay ledger.
    #[norito(default = "TokenConfig::default_replay_store_path")]
    pub replay_store_path: PathBuf,
    /// Hex-encoded list of revoked token identifiers.
    #[norito(default)]
    pub revocation_list_hex: Vec<String>,
    /// Path to a file containing revoked token identifiers.
    #[norito(default)]
    pub revocation_list_path: Option<PathBuf>,
    /// Optional refresh cadence for reloading revocation files.
    #[norito(default)]
    pub revocation_refresh_secs: Option<u64>,
}
impl TokenConfig {
    const fn default_max_ttl_secs() -> u64 {
        900
    }
    const fn default_clock_skew_secs() -> u64 {
        5
    }
    const fn default_replay_store_capacity() -> usize {
        8_192
    }
    fn default_replay_store_path() -> PathBuf {
        PathBuf::from("./storage/soranet/token_replays.norito")
    }
    fn apply_defaults(&mut self) {
        if self.max_ttl_secs == 0 {
            self.max_ttl_secs = Self::default_max_ttl_secs();
        }
        if self.clock_skew_secs == 0 {
            self.clock_skew_secs = Self::default_clock_skew_secs();
        }
        if self.replay_store_capacity == 0 {
            self.replay_store_capacity = Self::default_replay_store_capacity();
        }
        if self.replay_store_path.as_os_str().is_empty() {
            self.replay_store_path = Self::default_replay_store_path();
        }
        if let Some(refresh) = self.revocation_refresh_secs.as_mut()
            && *refresh == 0
        {
            *refresh = 30;
        }
    }
    fn validate(&self) -> Result<(), ConfigError> {
        validate_config_list_len(
            "pow.token.revocation_list_hex",
            self.revocation_list_hex.len(),
        )
        .map_err(ConfigError::Token)?;
        if self.replay_store_capacity > TOKEN_STORE_MAX_ENTRIES_V1 {
            return Err(ConfigError::Token(format!(
                "pow.token.replay_store_capacity must not exceed the first-release limit of {TOKEN_STORE_MAX_ENTRIES_V1}"
            )));
        }
        if !self.enabled {
            return Ok(());
        }
        let Some(public_hex) = self.issuer_public_key_hex.as_ref() else {
            return Err(ConfigError::Token(
                "pow.token.issuer_public_key_hex must be set when pow.token.enabled = true"
                    .to_string(),
            ));
        };
        if public_hex.is_empty() {
            return Err(ConfigError::Token(
                "pow.token.issuer_public_key_hex must not be empty".to_string(),
            ));
        }
        for (idx, value) in self.revocation_list_hex.iter().enumerate() {
            if value.len() != 64 {
                return Err(ConfigError::Token(format!(
                    "pow.token.revocation_list_hex[{idx}] must contain exactly 64 hex characters"
                )));
            }
            match hex::decode(value) {
                Ok(bytes) if bytes.len() == 32 => {}
                Ok(_) => {
                    return Err(ConfigError::Token(format!(
                        "pow.token.revocation_list_hex[{idx}] must decode to 32 bytes"
                    )));
                }
                Err(err) => {
                    return Err(ConfigError::Hex {
                        field: format!("pow.token.revocation_list_hex[{idx}]"),
                        kind: err,
                    });
                }
            }
        }
        if let Some(path) = &self.revocation_list_path
            && path.as_os_str().is_empty()
        {
            return Err(ConfigError::Token(
                "pow.token.revocation_list_path must not be empty".to_string(),
            ));
        }
        if self.replay_store_capacity == 0 {
            return Err(ConfigError::Token(
                "pow.token.replay_store_capacity must be greater than zero".to_string(),
            ));
        }
        if self.replay_store_path.as_os_str().is_empty() {
            return Err(ConfigError::Token(
                "pow.token.replay_store_path must not be empty".to_string(),
            ));
        }
        self.replay_retention_secs()?;
        Ok(())
    }
    fn replay_retention_secs(&self) -> Result<u64, ConfigError> {
        let skew_allowance = self.clock_skew_secs.checked_mul(2).ok_or_else(|| {
            ConfigError::Token(
                "2 * pow.token.clock_skew_secs overflows the replay retention window".to_string(),
            )
        })?;
        self.max_ttl_secs
            .checked_add(skew_allowance)
            .ok_or_else(|| {
                ConfigError::Token(
                    "pow.token max_ttl_secs + 2 * clock_skew_secs must not overflow".to_string(),
                )
            })
    }
    fn build_policy(&self) -> Result<Option<TokenPolicySource>, ConfigError> {
        if !self.enabled {
            return Ok(None);
        }
        let public_hex = self.issuer_public_key_hex.as_ref().ok_or_else(|| {
            ConfigError::Token(
                "pow.token.issuer_public_key_hex must be set when pow.token.enabled = true"
                    .to_string(),
            )
        })?;
        let public_key = hex::decode(public_hex).map_err(|kind| ConfigError::Hex {
            field: "pow.token.issuer_public_key_hex".to_string(),
            kind,
        })?;
        let replay_ttl_secs = self.replay_retention_secs()?;
        let store_limits = TokenStoreLimits::new(
            self.replay_store_capacity,
            Duration::from_secs(replay_ttl_secs),
        )
        .map_err(|err| {
            ConfigError::Token(format!("invalid pow.token replay store settings: {err}"))
        })?;
        let replay_store_path =
            absolute_replay_state_path(&self.replay_store_path).map_err(|err| {
                ConfigError::Token(format!(
                    "failed to resolve pow.token replay store path ({}): {err}",
                    self.replay_store_path.display()
                ))
            })?;
        let persistent =
            PersistentTokenStore::load(&replay_store_path, store_limits, SystemTime::now())
                .map_err(|err| {
                    ConfigError::Token(format!(
                        "failed to load pow.token replay store ({}): {err}",
                        replay_store_path.display()
                    ))
                })?;
        let store: Arc<Mutex<dyn TokenStore + Send>> = Arc::new(Mutex::new(persistent));
        let verifier = AdmissionTokenVerifier::try_new(
            MlDsaSuite::MlDsa44,
            public_key,
            Duration::from_secs(self.max_ttl_secs),
            Duration::from_secs(self.clock_skew_secs),
            store,
        )
        .map_err(|err| {
            ConfigError::Token(format!(
                "invalid pow.token.issuer_public_key_hex verifier key: {err}"
            ))
        })?;
        let mut revocations = Vec::with_capacity(self.revocation_list_hex.len());
        for (idx, value) in self.revocation_list_hex.iter().enumerate() {
            let bytes = hex::decode(value).map_err(|kind| ConfigError::Hex {
                field: format!("pow.token.revocation_list_hex[{idx}]"),
                kind,
            })?;
            if bytes.len() != 32 {
                return Err(ConfigError::Token(format!(
                    "pow.token.revocation_list_hex[{idx}] must decode to 32 bytes"
                )));
            }
            let mut id = [0u8; 32];
            id.copy_from_slice(&bytes);
            revocations.push(id);
        }
        if let Some(path) = &self.revocation_list_path {
            let ids = read_revocation_file(path).map_err(|err| {
                ConfigError::Token(format!(
                    "failed to load pow.token.revocation_list_path ({}): {err}",
                    path.display()
                ))
            })?;
            revocations.extend(ids);
        }
        Ok(Some(TokenPolicySource {
            verifier,
            revocations,
        }))
    }
}
/// Emergency throttle configuration sourced from directory consensus.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct EmergencyThrottleConfig {
    /// Expected directory commit hashes that activate the throttle.
    #[norito(default)]
    pub descriptor_commit_hex: Vec<String>,
    /// Optional path to an on-disk throttle descriptor.
    #[norito(default)]
    pub file_path: Option<PathBuf>,
    /// Cooldown before resuming normal operation once throttled.
    #[norito(default = "EmergencyThrottleConfig::default_cooldown_secs")]
    pub cooldown_secs: u64,
    /// Interval for reloading throttle descriptors.
    #[norito(default = "EmergencyThrottleConfig::default_refresh_secs")]
    pub refresh_secs: u64,
}
impl EmergencyThrottleConfig {
    const fn default_cooldown_secs() -> u64 {
        300
    }
    const fn default_refresh_secs() -> u64 {
        30
    }
    pub fn apply_defaults(&mut self) -> Result<(), ConfigError> {
        if self.cooldown_secs == 0 {
            self.cooldown_secs = Self::default_cooldown_secs();
        }
        if self.refresh_secs == 0 {
            self.refresh_secs = Self::default_refresh_secs();
        }
        validate_config_list_len(
            "pow.emergency_throttle.descriptor_commit_hex",
            self.descriptor_commit_hex.len(),
        )
        .map_err(ConfigError::EmergencyThrottle)?;
        for (idx, hex_value) in self.descriptor_commit_hex.iter().enumerate() {
            if hex_value.len() != 64 {
                return Err(ConfigError::EmergencyThrottle(format!(
                    "descriptor_commit_hex[{idx}] must contain exactly 64 hex characters"
                )));
            }
            capability::parse_descriptor_commit_hex(hex_value).map_err(|_| {
                ConfigError::EmergencyThrottle(format!(
                    "descriptor_commit_hex[{idx}] must decode to 32 bytes"
                ))
            })?;
        }
        Ok(())
    }
}
/// Guard directory snapshot validation configuration.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct GuardDirectoryConfig {
    /// Path to the guard directory snapshot.
    pub snapshot_path: PathBuf,
    /// Required domain-separated BLAKE3 digest of the exact snapshot bytes.
    ///
    /// This value must be obtained through a trust path independent of `snapshot_path`; the
    /// snapshot's embedded `directory_hash` does not authenticate its embedded issuer records.
    pub expected_snapshot_digest_hex: String,
    /// Optional path to a pinning proof associated with the snapshot.
    #[norito(default)]
    pub pinning_proof_path: Option<PathBuf>,
}
impl GuardDirectoryConfig {
    pub fn apply_defaults(&mut self) -> Result<(), ConfigError> {
        if self.expected_snapshot_digest_hex.len() != 64
            || !self
                .expected_snapshot_digest_hex
                .as_bytes()
                .iter()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
        {
            return Err(ConfigError::GuardDirectory(
                "expected_snapshot_digest_hex must be exactly 64 lowercase hexadecimal characters"
                    .to_string(),
            ));
        }
        self.expected_snapshot_digest()?;
        Ok(())
    }
    #[must_use]
    pub fn snapshot_path(&self) -> &Path {
        &self.snapshot_path
    }
    /// Decode the externally provisioned exact snapshot digest.
    ///
    /// # Errors
    /// Returns an error unless the configured value is exactly 32 hex-encoded bytes.
    pub fn expected_snapshot_digest(&self) -> Result<[u8; 32], ConfigError> {
        let raw = hex::decode(&self.expected_snapshot_digest_hex).map_err(|_| {
            ConfigError::GuardDirectory(
                "expected_snapshot_digest_hex must decode to 32 bytes".to_string(),
            )
        })?;
        if raw.len() != 32 {
            return Err(ConfigError::GuardDirectory(
                "expected_snapshot_digest_hex must decode to 32 bytes".to_string(),
            ));
        }
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&raw);
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(ConfigError::GuardDirectory(
                "expected_snapshot_digest_hex must not be all zero".to_string(),
            ));
        }
        Ok(bytes)
    }
    #[must_use]
    pub fn pinning_proof_path(&self) -> Option<&Path> {
        self.pinning_proof_path.as_deref()
    }
}
/// Admission quotas applied to inbound circuits.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
pub struct QuotaConfig {
    /// Burst of circuits permitted from a single remote before throttling.
    #[norito(default = "QuotaConfig::default_per_remote_burst")]
    pub per_remote_burst: u32,
    /// Window (seconds) over which `per_remote_burst` is measured.
    #[norito(default = "QuotaConfig::default_per_remote_window_secs")]
    pub per_remote_window_secs: u64,
    /// Cooldown applied after exceeding a quota window.
    #[norito(default = "QuotaConfig::default_cooldown_secs")]
    pub cooldown_secs: u64,
    /// Maximum entries retained in the quota tracker.
    #[norito(default = "QuotaConfig::default_max_entries")]
    pub max_entries: usize,
}
impl Default for QuotaConfig {
    fn default() -> Self {
        Self {
            per_remote_burst: Self::default_per_remote_burst(),
            per_remote_window_secs: Self::default_per_remote_window_secs(),
            cooldown_secs: Self::default_cooldown_secs(),
            max_entries: Self::default_max_entries(),
        }
    }
}
impl QuotaConfig {
    const fn default_per_remote_burst() -> u32 {
        40
    }
    const fn default_per_remote_window_secs() -> u64 {
        60
    }
    const fn default_cooldown_secs() -> u64 {
        20
    }
    const fn default_max_entries() -> usize {
        4_096
    }
    pub fn apply_defaults(&mut self) {
        if self.per_remote_window_secs == 0 {
            self.per_remote_window_secs = Self::default_per_remote_window_secs();
        }
        if self.cooldown_secs == 0 {
            self.cooldown_secs = Self::default_cooldown_secs();
        }
        if self.max_entries == 0 {
            self.max_entries = Self::default_max_entries();
        }
    }
    /// Validate the first-release quota-tracker memory corridor.
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.validate_named("quotas")
    }
    fn validate_named(&self, path: &str) -> Result<(), ConfigError> {
        if self
            .per_remote_window_secs
            .checked_add(self.cooldown_secs)
            .is_none()
        {
            return Err(ConfigError::Quota(format!(
                "{path}.per_remote_window_secs + cooldown_secs must not overflow u64 seconds"
            )));
        }
        if self.max_entries > QUOTA_TRACKER_MAX_ENTRIES_V1 {
            return Err(ConfigError::Quota(format!(
                "{path}.max_entries ({}) exceeds the first-release limit of {QUOTA_TRACKER_MAX_ENTRIES_V1}",
                self.max_entries
            )));
        }
        Ok(())
    }
}
/// Optional overrides for quota configuration per relay hop.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize, Default)]
pub struct HopQuotaOverrides {
    /// Entry-relay quota overrides.
    #[norito(default)]
    pub entry: Option<QuotaConfig>,
    /// Middle-relay quota overrides.
    #[norito(default)]
    pub middle: Option<QuotaConfig>,
    /// Exit-relay quota overrides.
    #[norito(default)]
    pub exit: Option<QuotaConfig>,
}
impl HopQuotaOverrides {
    fn apply_defaults(&mut self) {
        if let Some(entry) = self.entry.as_mut() {
            entry.apply_defaults();
        }
        if let Some(middle) = self.middle.as_mut() {
            middle.apply_defaults();
        }
        if let Some(exit) = self.exit.as_mut() {
            exit.apply_defaults();
        }
    }
    fn validate(&self) -> Result<(), ConfigError> {
        for (path, quota) in [
            ("quotas_per_mode.entry", self.entry.as_ref()),
            ("quotas_per_mode.middle", self.middle.as_ref()),
            ("quotas_per_mode.exit", self.exit.as_ref()),
        ] {
            if let Some(quota) = quota {
                quota.validate_named(path)?;
            }
        }
        Ok(())
    }
    fn for_mode(&self, mode: RelayMode) -> Option<QuotaConfig> {
        match mode {
            RelayMode::Entry => self.entry.clone(),
            RelayMode::Middle => self.middle.clone(),
            RelayMode::Exit => self.exit.clone(),
        }
    }
}
/// Slowloris-style connection detection thresholds.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct SlowlorisConfig {
    /// Whether slowloris detection is enabled.
    #[norito(default = "SlowlorisConfig::default_enabled")]
    pub enabled: bool,
    /// Maximum time allowed to complete a handshake.
    #[norito(default = "SlowlorisConfig::default_max_handshake_millis")]
    pub max_handshake_millis: u64,
    /// Number of timeouts tolerated within a window before penalising.
    #[norito(default = "SlowlorisConfig::default_timeout_threshold")]
    pub timeout_threshold: u32,
    /// Observation window for counting timeouts.
    #[norito(default = "SlowlorisConfig::default_window_secs")]
    pub window_secs: u64,
    /// Penalty duration applied once the threshold is exceeded.
    #[norito(default = "SlowlorisConfig::default_penalty_secs")]
    pub penalty_secs: u64,
}
impl Default for SlowlorisConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_handshake_millis: Self::default_max_handshake_millis(),
            timeout_threshold: Self::default_timeout_threshold(),
            window_secs: Self::default_window_secs(),
            penalty_secs: Self::default_penalty_secs(),
        }
    }
}
impl SlowlorisConfig {
    const fn default_enabled() -> bool {
        true
    }
    const fn default_max_handshake_millis() -> u64 {
        1500
    }
    const fn default_timeout_threshold() -> u32 {
        3
    }
    const fn default_window_secs() -> u64 {
        60
    }
    const fn default_penalty_secs() -> u64 {
        45
    }
    pub fn apply_defaults(&mut self) {
        if self.max_handshake_millis == 0 {
            self.max_handshake_millis = Self::default_max_handshake_millis();
        }
        if self.timeout_threshold == 0 {
            self.timeout_threshold = Self::default_timeout_threshold();
        }
        if self.window_secs == 0 {
            self.window_secs = Self::default_window_secs();
        }
        if self.penalty_secs == 0 {
            self.penalty_secs = Self::default_penalty_secs();
        }
    }
}
/// Stream padding parameters.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct PaddingConfig {
    /// Size of each padding cell in bytes.
    pub cell_size: u16,
    /// Maximum idle time before injecting cover padding.
    pub max_idle_millis: u64,
    /// Optional global egress rate limit for padding bytes per second.
    #[norito(default = "PaddingConfig::default_global_rate_limit_bytes_per_sec")]
    pub global_rate_limit_bytes_per_sec: u64,
    /// Token bucket burst allowance for padding traffic.
    #[norito(default = "PaddingConfig::default_burst_bytes")]
    pub burst_bytes: u64,
}
impl PaddingConfig {
    const IPV6_MIN_MTU_BYTES: u16 = 1_280;
    const UDP_IPV6_OVERHEAD_BYTES: u16 = 48;
    const MIN_NOISE_FRAMING_BYTES: u16 = 96;
    const fn default_global_rate_limit_bytes_per_sec() -> u64 {
        0
    }
    const fn default_burst_bytes() -> u64 {
        0
    }
    const fn mtu_guard_bytes() -> u16 {
        Self::UDP_IPV6_OVERHEAD_BYTES + Self::MIN_NOISE_FRAMING_BYTES
    }
    /// Maximum padding cell payload that still fits below the IPv6 minimum MTU once UDP/Noise framing is applied.
    pub const fn max_cell_size_bytes() -> u16 {
        Self::IPV6_MIN_MTU_BYTES - Self::mtu_guard_bytes()
    }
    /// Clamp a padding cell size to the MTU-safe envelope.
    pub const fn clamp_cell_size(cell_size: u16) -> u16 {
        if cell_size <= Self::max_cell_size_bytes() {
            cell_size
        } else {
            Self::max_cell_size_bytes()
        }
    }
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.cell_size == 0 {
            return Err(ConfigError::Padding(
                "padding.cell_size must be non-zero".to_string(),
            ));
        }
        let max = Self::max_cell_size_bytes();
        if self.cell_size > max {
            return Err(ConfigError::Padding(format!(
                "padding.cell_size ({}) exceeds MTU-safe limit of {max} bytes (IPv6 MTU {} minus {} bytes reserved for UDP + Norito/Noise framing)",
                self.cell_size,
                Self::IPV6_MIN_MTU_BYTES,
                Self::mtu_guard_bytes(),
            )));
        }
        Ok(())
    }
}
impl Default for PaddingConfig {
    fn default() -> Self {
        Self {
            cell_size: 1024,
            max_idle_millis: 250,
            global_rate_limit_bytes_per_sec: Self::default_global_rate_limit_bytes_per_sec(),
            burst_bytes: Self::default_burst_bytes(),
        }
    }
}
/// Capability advertisement for authenticated constant-rate transport lanes.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct ConstantRateCapabilityConfig {
    /// Whether constant-rate transport support is advertised.
    #[norito(default = "ConstantRateCapabilityConfig::default_enabled")]
    pub enabled: bool,
    /// Protocol version for the capability handshake.
    #[norito(default = "ConstantRateCapabilityConfig::default_version")]
    pub version: u8,
    /// Whether to require peers to use the authenticated fixed-rate DATAGRAM mux.
    #[norito(default = "ConstantRateCapabilityConfig::default_strict")]
    pub strict: bool,
}
impl ConstantRateCapabilityConfig {
    const fn default_enabled() -> bool {
        false
    }
    const fn default_version() -> u8 {
        1
    }
    const fn default_strict() -> bool {
        false
    }
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.enabled && self.version != 1 {
            return Err(ConfigError::ConstantRateCapability(format!(
                "constant-rate version {} is not supported",
                self.version
            )));
        }
        if self.enabled && self.strict {
            return Err(ConfigError::ConstantRateCapability(
                "strict constant-rate mode is unavailable pending end-to-end transport requalification with locked Quinn 0.11.12 / quinn-proto 0.11.19"
                    .to_owned(),
            ));
        }
        Ok(())
    }
    pub fn capability(&self) -> capability::ConstantRateCapability {
        capability::ConstantRateCapability {
            version: self.version,
            mode: if self.strict {
                ConstantRateMode::Strict
            } else {
                ConstantRateMode::BestEffort
            },
            cell_bytes: CONSTANT_RATE_CELL_BYTES as u16,
        }
    }
}
/// Per-client congestion control parameters.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct CongestionConfig {
    /// Maximum concurrent circuits permitted from a single client.
    #[norito(default = "CongestionConfig::default_max_circuits")]
    pub max_circuits_per_client: u32,
    /// Maximum concurrent circuits retained across all clients.
    #[norito(default = "CongestionConfig::default_max_active_circuits")]
    pub max_active_circuits: usize,
    /// Cooldown applied between circuit creations to avoid bursts.
    #[norito(default = "CongestionConfig::default_handshake_cooldown_millis")]
    pub handshake_cooldown_millis: u64,
}
impl Default for CongestionConfig {
    fn default() -> Self {
        Self {
            max_circuits_per_client: Self::default_max_circuits(),
            max_active_circuits: Self::default_max_active_circuits(),
            handshake_cooldown_millis: Self::default_handshake_cooldown_millis(),
        }
    }
}
impl CongestionConfig {
    const fn default_max_circuits() -> u32 {
        8
    }
    const fn default_max_active_circuits() -> usize {
        4_096
    }
    const fn default_handshake_cooldown_millis() -> u64 {
        200
    }
    pub fn apply_defaults(&mut self) {
        if self.max_circuits_per_client == 0 {
            self.max_circuits_per_client = Self::default_max_circuits();
        }
        if self.max_active_circuits == 0 {
            self.max_active_circuits = Self::default_max_active_circuits();
        }
        if self.handshake_cooldown_millis == 0 {
            self.handshake_cooldown_millis = Self::default_handshake_cooldown_millis();
        }
    }
    fn validate(&mut self) -> Result<(), ConfigError> {
        self.apply_defaults();
        if self.max_active_circuits > CONGESTION_MAX_ACTIVE_CIRCUITS_V1 {
            return Err(ConfigError::Congestion(format!(
                "congestion.max_active_circuits ({}) exceeds the first-release limit of {CONGESTION_MAX_ACTIVE_CIRCUITS_V1}",
                self.max_active_circuits
            )));
        }
        let per_client = usize::try_from(self.max_circuits_per_client).unwrap_or(usize::MAX);
        if per_client > self.max_active_circuits {
            return Err(ConfigError::Congestion(format!(
                "congestion.max_circuits_per_client ({}) must not exceed congestion.max_active_circuits ({})",
                self.max_circuits_per_client, self.max_active_circuits
            )));
        }
        Ok(())
    }
}
/// Compliance logging settings.
#[derive(Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
pub struct ComplianceConfig {
    /// Whether compliance logging is enabled.
    #[norito(default)]
    pub enable: bool,
    /// Path to the compliance log file.
    #[norito(default)]
    pub log_path: Option<PathBuf>,
    /// Owner-private file containing the 32-byte anonymisation key as lowercase hex.
    #[norito(default)]
    pub hash_salt_path: Option<PathBuf>,
    /// Maximum size of the compliance log before rotation.
    #[norito(default = "ComplianceConfig::default_max_log_bytes")]
    pub max_log_bytes: u64,
    /// Maximum number of rotated compliance log files to keep.
    #[norito(default = "ComplianceConfig::default_max_backup_files")]
    pub max_backup_files: u8,
    /// Optional spool directory for compliance pipeline staging.
    #[norito(default)]
    pub pipeline_spool_dir: Option<PathBuf>,
}
impl Default for ComplianceConfig {
    fn default() -> Self {
        Self {
            enable: false,
            log_path: None,
            hash_salt_path: None,
            max_log_bytes: Self::default_max_log_bytes(),
            max_backup_files: Self::default_max_backup_files(),
            pipeline_spool_dir: None,
        }
    }
}
impl ComplianceConfig {
    const fn default_max_log_bytes() -> u64 {
        64 * 1024 * 1024
    }
    const fn default_max_backup_files() -> u8 {
        5
    }
    pub fn apply_defaults(&mut self) -> Result<(), ConfigError> {
        if self.enable && self.log_path.is_none() {
            return Err(ConfigError::Compliance(
                "compliance logging enabled but `log_path` not provided".to_string(),
            ));
        }
        if self.enable
            && self
                .hash_salt_path
                .as_ref()
                .is_none_or(|path| path.as_os_str().is_empty())
        {
            return Err(ConfigError::Compliance(
                "compliance logging enabled but owner-private `hash_salt_path` not provided"
                    .to_string(),
            ));
        }
        if self.max_log_bytes == 0 {
            self.max_log_bytes = Self::default_max_log_bytes();
        }
        if self.max_backup_files == 0 {
            self.max_backup_files = Self::default_max_backup_files();
        }
        Ok(())
    }
    pub fn log_path(&self) -> Option<&Path> {
        self.log_path.as_deref()
    }
    pub fn hash_salt_bytes(&self) -> Result<Option<[u8; 32]>, ConfigError> {
        let Some(path) = self.hash_salt_path.as_ref() else {
            return Ok(None);
        };
        let mut encoded = read_bounded_private_regular_file(path, 64, "compliance hash salt")
            .map_err(|error| {
                ConfigError::Compliance(format!(
                    "failed to read compliance.hash_salt_path {}: {error}",
                    path.display()
                ))
            })?;
        let mut salt = [0u8; 32];
        let decoded = (|| {
            if encoded.len() != 64
                || !encoded
                    .iter()
                    .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
            {
                return Err(ConfigError::Compliance(
                    "compliance hash salt file must contain exactly 64 lowercase hexadecimal bytes with no newline"
                        .to_string(),
                ));
            }
            hex::decode_to_slice(&encoded, &mut salt).map_err(|error| {
                ConfigError::Compliance(format!("invalid compliance hash salt: {error}"))
            })?;
            if salt.iter().all(|byte| *byte == salt[0]) {
                return Err(ConfigError::Compliance(
                    "compliance hash salt must not be an all-zero or repeated-byte degenerate key"
                        .to_string(),
                ));
            }
            Ok(())
        })();
        encoded.clear();
        match decoded {
            Ok(()) => {
                let result = salt;
                zeroize::Zeroize::zeroize(&mut salt);
                Ok(Some(result))
            }
            Err(error) => {
                zeroize::Zeroize::zeroize(&mut salt);
                Err(error)
            }
        }
    }
    pub fn pipeline_spool_dir(&self) -> Option<&Path> {
        self.pipeline_spool_dir.as_deref()
    }
}
impl std::fmt::Debug for ComplianceConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ComplianceConfig")
            .field("enable", &self.enable)
            .field("log_path", &self.log_path)
            .field(
                "hash_salt_path",
                &self.hash_salt_path.as_ref().map(|_| "<redacted>"),
            )
            .field("max_log_bytes", &self.max_log_bytes)
            .field("max_backup_files", &self.max_backup_files)
            .field("pipeline_spool_dir", &self.pipeline_spool_dir)
            .finish()
    }
}
/// Advertised KEM capability in the handshake policy.
#[derive(Debug, Clone, JsonDeserialize, JsonSerialize)]
pub struct KemPolicyEntry {
    /// Identifier of the KEM suite (`ml-kem-512`, `ml-kem-768`, or `ml-kem-1024`).
    pub id: String,
    /// Whether this KEM must be supported by peers.
    #[norito(default)]
    pub required: bool,
}
/// Advertised signature capability in the handshake policy.
#[derive(Debug, Clone, JsonDeserialize, JsonSerialize)]
pub struct SignaturePolicyEntry {
    /// Identifier of the v1 transcript signature suite (`dilithium3`).
    pub id: String,
    /// Whether this signature suite must be supported by peers.
    #[norito(default)]
    pub required: bool,
}
/// GREASE TLV entry that the relay appends to handshake responses.
#[derive(Debug, Clone, JsonDeserialize, JsonSerialize)]
pub struct GreasePolicyEntry {
    /// TLV type reserved for GREASE.
    pub typ: u16,
    /// Hex-encoded GREASE payload value.
    pub value_hex: String,
}
/// Handshake policy describing relay capabilities.
#[derive(Debug, Clone, JsonDeserialize, JsonSerialize)]
pub struct HandshakePolicy {
    /// KEM suites advertised during capability negotiation.
    #[norito(default)]
    pub kem: Vec<KemPolicyEntry>,
    /// Signature suites advertised during capability negotiation.
    #[norito(default)]
    pub signatures: Vec<SignaturePolicyEntry>,
    /// Descriptor commit hash expected in peer advertisements.
    #[norito(default)]
    pub descriptor_commit_hex: Option<String>,
    /// Extra GREASE TLVs appended to handshake responses.
    #[norito(default)]
    pub grease: Vec<GreasePolicyEntry>,
    /// Optional path to a descriptor manifest for key extraction.
    #[norito(default)]
    pub descriptor_manifest_path: Option<PathBuf>,
    /// Optional certificate validation parameters.
    #[norito(default)]
    pub certificate: Option<CertificateConfig>,
}
/// Certificate verification configuration.
#[derive(Debug, Clone, JsonDeserialize, JsonSerialize)]
pub struct CertificateConfig {
    /// Path to the canonical SRCv2 CBOR certificate bundle.
    pub bundle_path: PathBuf,
    /// Hex-encoded Ed25519 issuer public key expected in the bundle.
    pub issuer_ed25519_hex: String,
    /// Hex-encoded ML-DSA-65 issuer public key expected in the bundle.
    ///
    /// First-release certificate admission always requires both the Ed25519
    /// witness signature and the ML-DSA-65 signature.
    #[norito(default)]
    pub issuer_mldsa_hex: String,
}
impl CertificateConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        let expected_ed25519_hex_len = 32 * 2;
        if self.issuer_ed25519_hex.len() != expected_ed25519_hex_len {
            return Err(ConfigError::Handshake(format!(
                "handshake.certificate.issuer_ed25519_hex must contain exactly {expected_ed25519_hex_len} hex characters"
            )));
        }
        let _ = hex::decode(&self.issuer_ed25519_hex).map_err(|kind| ConfigError::Hex {
            field: "handshake.certificate.issuer_ed25519_hex".to_string(),
            kind,
        })?;
        if self.issuer_mldsa_hex.is_empty() {
            return Err(ConfigError::Handshake(
                "handshake.certificate.issuer_mldsa_hex is required by the first-release dual-signature policy"
                    .to_string(),
            ));
        }
        let expected_mldsa_len = MlDsaSuite::MlDsa65.public_key_len();
        let expected_mldsa_hex_len = expected_mldsa_len * 2;
        if self.issuer_mldsa_hex.len() != expected_mldsa_hex_len {
            return Err(ConfigError::Handshake(format!(
                "handshake.certificate.issuer_mldsa_hex must contain exactly {expected_mldsa_hex_len} hex characters"
            )));
        }
        let issuer_mldsa =
            hex::decode(&self.issuer_mldsa_hex).map_err(|kind| ConfigError::Hex {
                field: "handshake.certificate.issuer_mldsa_hex".to_string(),
                kind,
            })?;
        if issuer_mldsa.len() != expected_mldsa_len {
            return Err(ConfigError::Handshake(format!(
                "handshake.certificate.issuer_mldsa_hex must decode to an ML-DSA-65 public key ({expected_mldsa_len} bytes)"
            )));
        }
        Ok(())
    }
    fn load_bundle(&self) -> Result<RelayCertificateBundleV2, ConfigError> {
        let bytes = read_bounded_direct_regular_file(
            &self.bundle_path,
            SRC_V2_MAX_BUNDLE_BYTES,
            "SRCv2 certificate bundle",
        )
        .map_err(|err| ConfigError::Certificate {
            path: self.bundle_path.clone(),
            message: format!("failed to read certificate bundle: {err}"),
        })?;
        RelayCertificateBundleV2::from_cbor(&bytes).map_err(|err| ConfigError::Certificate {
            path: self.bundle_path.clone(),
            message: format!("failed to parse certificate bundle: {err}"),
        })
    }
    fn parse_issuer_ed25519(&self) -> Result<VerifyingKey, ConfigError> {
        let bytes = hex::decode(&self.issuer_ed25519_hex).map_err(|kind| ConfigError::Hex {
            field: "handshake.certificate.issuer_ed25519_hex".to_string(),
            kind,
        })?;
        let array: [u8; 32] =
            bytes
                .as_slice()
                .try_into()
                .map_err(|_| ConfigError::Certificate {
                    path: self.bundle_path.clone(),
                    message: "issuer_ed25519_hex must decode to 32 bytes".to_string(),
                })?;
        checked_ed25519_verifying_key_from_bytes(&array).map_err(|err| ConfigError::Certificate {
            path: self.bundle_path.clone(),
            message: format!("failed to parse issuer Ed25519 key: {err}"),
        })
    }
    fn parse_issuer_mldsa(&self) -> Result<Vec<u8>, ConfigError> {
        hex::decode(&self.issuer_mldsa_hex).map_err(|kind| ConfigError::Hex {
            field: "handshake.certificate.issuer_mldsa_hex".to_string(),
            kind,
        })
    }
}
/// Private relay identity material decoded from the exact v1 descriptor manifest.
///
/// This owner is deliberately non-cloneable. Callers consume the two signing
/// identities from one immutable manifest snapshot.
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
pub(crate) struct ManifestSecrets {
    ed25519_private_key: [u8; ED25519_IDENTITY_SEED_LEN_V1],
    mldsa65_private_key: Vec<u8>,
}
impl ManifestSecrets {
    #[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
    pub(crate) fn into_private_keys(mut self) -> ([u8; ED25519_IDENTITY_SEED_LEN_V1], Vec<u8>) {
        let ed25519 = std::mem::take(&mut self.ed25519_private_key);
        let mldsa65 = std::mem::take(&mut self.mldsa65_private_key);
        (ed25519, mldsa65)
    }

    #[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
    fn clear_private_material(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.ed25519_private_key);
        clear_sensitive_bytes(&mut self.mldsa65_private_key);
    }
}
impl fmt::Debug for ManifestSecrets {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ManifestSecrets")
            .field("ed25519_private_key", &"<redacted>")
            .field("mldsa65_private_key", &"<redacted>")
            .finish()
    }
}
impl Drop for ManifestSecrets {
    fn drop(&mut self) {
        self.clear_private_material();
    }
}
impl Default for HandshakePolicy {
    fn default() -> Self {
        Self {
            kem: vec![KemPolicyEntry {
                id: "ml-kem-768".to_string(),
                required: true,
            }],
            signatures: vec![SignaturePolicyEntry {
                id: "dilithium3".to_string(),
                required: true,
            }],
            descriptor_commit_hex: None,
            grease: vec![
                GreasePolicyEntry {
                    typ: 0x7F10,
                    value_hex: "deadbeef".to_string(),
                },
                GreasePolicyEntry {
                    typ: 0x7F11,
                    value_hex: "cafebabe".to_string(),
                },
            ],
            descriptor_manifest_path: None,
            certificate: None,
        }
    }
}
impl HandshakePolicy {
    pub fn apply_defaults(&mut self) {
        if self.kem.is_empty() {
            self.kem = HandshakePolicy::default().kem;
        }
        if self.signatures.is_empty() {
            self.signatures = HandshakePolicy::default().signatures;
        }
        if self.grease.is_empty() {
            self.grease = HandshakePolicy::default().grease;
        }
    }
    pub fn validate(&self) -> Result<(), ConfigError> {
        validate_config_list_len("handshake.kem", self.kem.len())
            .map_err(ConfigError::Handshake)?;
        validate_config_list_len("handshake.signatures", self.signatures.len())
            .map_err(ConfigError::Handshake)?;
        validate_config_list_len("handshake.grease", self.grease.len())
            .map_err(ConfigError::Handshake)?;
        if self.kem.is_empty() {
            return Err(ConfigError::Handshake(
                "handshake.kem list cannot be empty".to_string(),
            ));
        }
        if self.signatures.is_empty() {
            return Err(ConfigError::Handshake(
                "handshake.signatures list cannot be empty".to_string(),
            ));
        }
        let mut seen_kem = [false; 256];
        for entry in &self.kem {
            let Some(id) = parse_kem_id(&entry.id) else {
                return Err(ConfigError::Handshake(format!(
                    "unknown KEM identifier `{}`",
                    entry.id
                )));
            };
            let slot = &mut seen_kem[usize::from(id.code())];
            if *slot {
                return Err(ConfigError::Handshake(format!(
                    "duplicate KEM identifier `{}`",
                    entry.id
                )));
            }
            *slot = true;
        }
        let mut seen_signature = [false; 256];
        for entry in &self.signatures {
            let Some(id) = parse_signature_id(&entry.id) else {
                return Err(ConfigError::Handshake(format!(
                    "unknown signature identifier `{}`",
                    entry.id
                )));
            };
            let slot = &mut seen_signature[usize::from(id.code())];
            if *slot {
                return Err(ConfigError::Handshake(format!(
                    "duplicate signature identifier `{}`",
                    entry.id
                )));
            }
            *slot = true;
        }
        if let Some(hex) = &self.descriptor_commit_hex {
            if hex.len() != 64 {
                return Err(ConfigError::Handshake(
                    "descriptor_commit_hex must contain exactly 64 hex characters".to_string(),
                ));
            }
            let _ = capability::parse_descriptor_commit_hex(hex).map_err(|_| {
                ConfigError::Handshake("descriptor_commit_hex must decode to 32 bytes".to_string())
            })?;
        }
        let mut configured_grease = Vec::with_capacity(self.grease.len());
        for grease in &self.grease {
            if !(0x7F00..=0x7FFF).contains(&grease.typ) {
                return Err(ConfigError::Handshake(format!(
                    "GREASE type {:04x} outside reserved range 0x7F00-0x7FFF",
                    grease.typ
                )));
            }
            let maximum_hex_len = usize::from(u16::MAX) * 2;
            if grease.value_hex.len() > maximum_hex_len {
                return Err(ConfigError::Handshake(format!(
                    "GREASE type {:04x} encoded value length {} exceeds u16::MAX decoded bytes ({maximum_hex_len} hex characters)",
                    grease.typ,
                    grease.value_hex.len()
                )));
            }
            let value = hex::decode(&grease.value_hex)
                .map_err(|err| ConfigError::Hex {
                    field: format!("handshake.grease[{:#06x}]", grease.typ),
                    kind: err,
                })
                .and_then(|value| {
                    validate_grease_value_len(grease.typ, value.len())?;
                    Ok(value)
                })?;
            configured_grease.push(GreaseEntry {
                ty: grease.typ,
                value,
            });
        }
        // Reserve every optional first-release relay capability here. Runtime
        // negotiation can add a certificate descriptor, constant-rate mode,
        // and both handshake suites even when they are absent from this policy.
        // Computing the base through the production encoders keeps admission
        // aligned with the canonical wire grammar rather than duplicating its
        // TLV sizes in configuration code.
        let worst_case_kem = parse_kem_id(&self.kem[0].id).ok_or_else(|| {
            ConfigError::Handshake("validated KEM identifier became unavailable".to_string())
        })?;
        let worst_case_signatures = self
            .signatures
            .iter()
            .map(|entry| {
                parse_signature_id(&entry.id)
                    .map(|id| capability::SignatureAdvertisement {
                        id,
                        required: entry.required,
                    })
                    .ok_or_else(|| {
                        ConfigError::Handshake(
                            "validated signature identifier became unavailable".to_string(),
                        )
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let constant_rate_cell_bytes = u16::try_from(CONSTANT_RATE_CELL_BYTES).map_err(|_| {
            ConfigError::Handshake("first-release constant-rate cell size exceeds u16".to_string())
        })?;
        let relay_capabilities = capability::encode_relay_advertisement(
            &capability::NegotiatedCapabilities {
                kem: capability::KemAdvertisement {
                    id: worst_case_kem,
                    required: self.kem[0].required,
                },
                signatures: worst_case_signatures,
                padding: u16::MAX,
                descriptor_commit: Some([0_u8; 32]),
                grease: configured_grease,
                constant_rate: Some(capability::ConstantRateCapability {
                    version: 1,
                    mode: ConstantRateMode::Strict,
                    cell_bytes: constant_rate_cell_bytes,
                }),
            },
            0x07,
        )
        .map_err(|error| {
            ConfigError::Handshake(format!(
                "failed to encode the worst-case relay capability vector: {error}"
            ))
        })?;
        let relay_capabilities = update_suite_list(
            &relay_capabilities,
            &[
                HandshakeSuite::Nk2Hybrid,
                HandshakeSuite::Nk3PqForwardSecure,
            ],
            true,
        )
        .map_err(|error| {
            ConfigError::Handshake(format!(
                "failed to encode the worst-case relay handshake suite list: {error}"
            ))
        })?;
        if relay_capabilities.len() > capability::MAX_CAP_VECTOR_LEN {
            return Err(ConfigError::Handshake(format!(
                "worst-case relay capability vector is {} bytes; first-release maximum is {} bytes",
                relay_capabilities.len(),
                capability::MAX_CAP_VECTOR_LEN
            )));
        }
        if let Some(certificate) = &self.certificate {
            certificate.validate()?;
        }
        Ok(())
    }
    pub fn descriptor_commit_bytes(&self) -> Result<Option<[u8; 32]>, ConfigError> {
        self.descriptor_commit_hex
            .as_ref()
            .map(|hex| {
                capability::parse_descriptor_commit_hex(hex).map_err(|_| {
                    ConfigError::Handshake(
                        "descriptor_commit_hex must decode to 32 bytes".to_string(),
                    )
                })
            })
            .transpose()
    }
    pub fn grease_entries(&self) -> Result<Vec<GreaseEntry>, ConfigError> {
        let mut entries = Vec::with_capacity(self.grease.len());
        for g in &self.grease {
            let value = hex::decode(&g.value_hex).map_err(|err| ConfigError::Hex {
                field: format!("handshake.grease[{:#06x}]", g.typ),
                kind: err,
            })?;
            validate_grease_value_len(g.typ, value.len())?;
            entries.push(GreaseEntry { ty: g.typ, value });
        }
        Ok(entries)
    }
    /// Load and verify the configured certificate at an explicit Unix second.
    ///
    /// Supplying time keeps configuration parsing deterministic and prevents a
    /// structurally valid but expired certificate from reaching the runtime.
    pub fn load_certificate_bundle_at(
        &self,
        at_unix: i64,
    ) -> Result<RelayCertificateBundleV2, ConfigError> {
        let certificate = self.certificate.as_ref().ok_or_else(|| {
            ConfigError::Handshake(
                "first-release relay authentication requires handshake.certificate".to_owned(),
            )
        })?;
        let bundle = certificate.load_bundle()?;
        let issuer_ed25519 = certificate.parse_issuer_ed25519()?;
        let issuer_mldsa = certificate.parse_issuer_mldsa()?;
        bundle
            .verify_at(&issuer_ed25519, issuer_mldsa.as_slice(), at_unix)
            .map_err(|err| ConfigError::Certificate {
                path: certificate.bundle_path.clone(),
                message: format!("certificate verification failed: {err}"),
            })?;
        Ok(bundle)
    }
    pub fn descriptor_manifest_path(&self) -> Option<&Path> {
        self.descriptor_manifest_path.as_deref()
    }
    #[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
    pub(crate) fn manifest_secrets(&self) -> Result<ManifestSecrets, ConfigError> {
        let path = self.descriptor_manifest_path().ok_or_else(|| {
            ConfigError::Handshake(
                "first-release relay authentication requires handshake.descriptor_manifest_path"
                    .to_owned(),
            )
        })?;
        let mut bytes = read_bounded_private_regular_file(
            path,
            DESCRIPTOR_MANIFEST_JSON_MAX_BYTES_V1,
            "RelayDescriptorManifestV1 JSON",
        )
        .map_err(|err| {
            manifest_error(path, format!("failed to read descriptor manifest: {err}"))
        })?;
        let value = (|| {
            norito::json::preflight_slice(&bytes, descriptor_manifest_json_preflight_limits_v1())
                .map_err(|err| {
                manifest_error(
                    path,
                    format!("descriptor manifest JSON admission failed: {err}"),
                )
            })?;
            norito::with_decode_limits_scope(DESCRIPTOR_MANIFEST_JSON_DECODE_LIMITS_V1, || {
                norito::json::from_slice(&bytes)
            })
            .map_err(|err| {
                manifest_error(
                    path,
                    format!("failed to parse descriptor manifest JSON: {err}"),
                )
            })
        })();
        bytes.clear();
        let value = SensitiveManifestJson(value?);
        parse_manifest_secrets_v1(&value.0).map_err(|message| manifest_error(path, message))
    }
}
struct SensitiveManifestJson(norito::json::Value);
impl Drop for SensitiveManifestJson {
    fn drop(&mut self) {
        clear_manifest_json_strings(&mut self.0);
    }
}
fn clear_manifest_json_strings(value: &mut norito::json::Value) {
    use norito::json::Value;
    match value {
        Value::String(string) => {
            let len = string.len();
            let mut bytes = std::mem::take(string).into_bytes();
            bytes.resize(bytes.capacity(), 0);
            zeroize::Zeroize::zeroize(bytes.as_mut_slice());
            bytes.truncate(len);
            *string = String::from_utf8(bytes).expect("zeroized string bytes are valid UTF-8");
        }
        Value::Array(values) => {
            for value in values {
                clear_manifest_json_strings(value);
            }
        }
        Value::Object(values) => {
            for value in values.values_mut() {
                clear_manifest_json_strings(value);
            }
        }
        _ => {}
    }
}
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
fn manifest_error(path: &Path, message: impl Into<String>) -> ConfigError {
    ConfigError::DescriptorManifest {
        path: path.to_path_buf(),
        message: message.into(),
    }
}
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
fn require_exact_manifest_fields(
    object: &norito::json::Map,
    object_name: &str,
    required: &[&str],
) -> Result<(), String> {
    if let Some(field) = object
        .keys()
        .find(|field| !required.contains(&field.as_str()))
    {
        return Err(format!(
            "descriptor manifest {object_name} contains unknown field `{field}`"
        ));
    }
    if let Some(field) = required.iter().find(|field| !object.contains_key(**field)) {
        return Err(format!(
            "descriptor manifest {object_name} is missing required field `{field}`"
        ));
    }
    Ok(())
}
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
fn parse_manifest_secrets_v1(value: &norito::json::Value) -> Result<ManifestSecrets, String> {
    let root = value
        .as_object()
        .ok_or_else(|| "descriptor manifest root must be a JSON object".to_owned())?;
    require_exact_manifest_fields(root, "root", &["version", "identity"])?;
    if root.get("version").and_then(norito::json::Value::as_u64) != Some(1) {
        return Err("descriptor manifest `version` must be the integer 1".to_owned());
    }
    let identity = root
        .get("identity")
        .and_then(norito::json::Value::as_object)
        .ok_or_else(|| "descriptor manifest `identity` must be a JSON object".to_owned())?;
    require_exact_manifest_fields(
        identity,
        "identity",
        &["ed25519_private_key_hex", "mldsa65_private_key_hex"],
    )?;
    let ed25519_hex = identity
        .get("ed25519_private_key_hex")
        .and_then(norito::json::Value::as_str)
        .ok_or_else(|| {
            "descriptor manifest `identity.ed25519_private_key_hex` must be a string".to_owned()
        })?;
    let mldsa65_hex = identity
        .get("mldsa65_private_key_hex")
        .and_then(norito::json::Value::as_str)
        .ok_or_else(|| {
            "descriptor manifest `identity.mldsa65_private_key_hex` must be a string".to_owned()
        })?;
    let mut secrets = ManifestSecrets {
        ed25519_private_key: decode_manifest_identity_seed(ed25519_hex)?,
        mldsa65_private_key: Vec::new(),
    };
    // Install the Ed25519 seed in its drop-scrubbing owner before the second
    // fallible decode so an invalid ML-DSA key cannot leave the seed in an
    // ordinary partially initialized stack value.
    secrets.mldsa65_private_key = decode_manifest_mldsa65_private_key(mldsa65_hex)?;
    Ok(secrets)
}
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
fn require_canonical_lowercase_hex(hex_value: &str, field: &str) -> Result<(), String> {
    if !hex_value
        .as_bytes()
        .iter()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
    {
        return Err(format!(
            "{field} must use canonical lowercase hexadecimal without whitespace or prefixes"
        ));
    }
    Ok(())
}
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
fn decode_manifest_identity_seed(
    hex_value: &str,
) -> Result<[u8; ED25519_IDENTITY_SEED_LEN_V1], String> {
    let expected_hex_len = ED25519_IDENTITY_SEED_LEN_V1 * 2;
    if hex_value.len() != expected_hex_len {
        return Err(format!(
            "identity.ed25519_private_key_hex must contain exactly {expected_hex_len} hex characters (got {})",
            hex_value.len()
        ));
    }
    require_canonical_lowercase_hex(hex_value, "identity.ed25519_private_key_hex")?;
    let mut seed = [0u8; ED25519_IDENTITY_SEED_LEN_V1];
    if let Err(err) = hex::decode_to_slice(hex_value, &mut seed) {
        zeroize::Zeroize::zeroize(&mut seed);
        return Err(format!(
            "identity.ed25519_private_key_hex is invalid: {err}"
        ));
    }
    if seed.iter().all(|byte| *byte == 0) {
        zeroize::Zeroize::zeroize(&mut seed);
        return Err("identity.ed25519_private_key_hex must not be all zero".to_owned());
    }
    Ok(seed)
}
#[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
fn decode_manifest_mldsa65_private_key(hex_value: &str) -> Result<Vec<u8>, String> {
    let field = "identity.mldsa65_private_key_hex";
    let expected_len = MlDsaSuite::MlDsa65.secret_key_len();
    let expected_hex_len = expected_len
        .checked_mul(2)
        .expect("ML-DSA-65 private-key length fits usize");
    if hex_value.len() != expected_hex_len {
        return Err(format!(
            "{field} must contain exactly {expected_hex_len} hex characters (got {})",
            hex_value.len()
        ));
    }
    require_canonical_lowercase_hex(hex_value, field)?;
    let mut decoded = SensitiveReadBuffer(vec![0; expected_len]);
    hex::decode_to_slice(hex_value, &mut decoded.0)
        .map_err(|err| format!("{field} is invalid: {err}"))?;
    if decoded.0.iter().all(|byte| *byte == 0) {
        return Err(format!("{field} must not be all zero"));
    }
    PrivateKey::from_bytes(Algorithm::MlDsa, &decoded.0)
        .map_err(|err| format!("{field} does not encode a valid ML-DSA-65 private key: {err}"))?;
    Ok(decoded.into_vec())
}
/// Relay configuration structure loaded from a JSON file.
#[derive(Debug, Clone, JsonDeserialize, JsonSerialize)]
pub struct RelayConfig {
    /// Operating mode for this relay (entry, middle, or exit).
    pub mode: RelayMode,
    /// QUIC listen address (host:port).
    pub listen: String,
    /// Optional admin HTTP interface address.
    pub admin_listen: Option<String>,
    /// File containing the bearer token for protected admin routes.
    ///
    /// Every enabled admin listener requires this file and must bind to a loopback address. Remote
    /// observability must use a separately secured proxy or sidecar.
    #[norito(default)]
    pub admin_auth_token_path: Option<PathBuf>,
    /// TLS settings for the QUIC endpoint.
    pub tls: Option<TlsConfig>,
    /// Proof-of-work admission configuration.
    pub pow: Option<PowConfig>,
    /// Stream padding defaults.
    pub padding: Option<PaddingConfig>,
    /// Handshake policy describing advertised capabilities.
    pub handshake: Option<HandshakePolicy>,
    /// Per-client congestion control settings.
    pub congestion: Option<CongestionConfig>,
    /// Compliance logging configuration.
    pub compliance: Option<ComplianceConfig>,
    /// Incentive logging configuration.
    pub incentives: Option<IncentiveLogConfig>,
    /// Exit routing configuration for Norito/Kaigi.
    #[norito(default)]
    pub exit_routing: ExitRoutingConfig,
    /// Optional VPN overlay configuration.
    #[norito(default)]
    pub vpn: Option<VpnConfig>,
    /// Privacy telemetry configuration.
    pub privacy: Option<PrivacyTelemetryConfig>,
    /// Guard directory validation configuration.
    #[norito(default)]
    pub guard_directory: Option<GuardDirectoryConfig>,
    /// Constant-rate capability advertisement settings.
    #[norito(default)]
    pub constant_rate_capability: Option<ConstantRateCapabilityConfig>,
    /// Constant-rate profile name to advertise.
    #[norito(default)]
    pub constant_rate_profile: ConstantRateProfileName,
}

fn reject_retired_config_fields(value: &norito::json::Value) -> Result<(), ConfigError> {
    if value
        .as_object()
        .and_then(|root| root.get("guard_directory"))
        .and_then(norito::json::Value::as_object)
        .is_some_and(|guard| guard.contains_key("allow_missing_entry"))
    {
        return Err(ConfigError::JsonAdmission(
            "retired configuration field `guard_directory.allow_missing_entry` is not accepted; a configured directory always requires exact authenticated relay membership"
                .to_owned(),
        ));
    }
    if value
        .as_object()
        .and_then(|root| root.get("tls"))
        .and_then(norito::json::Value::as_object)
        .is_some_and(|tls| tls.contains_key("self_signed_subject"))
    {
        return Err(ConfigError::JsonAdmission(
            "retired configuration field `tls.self_signed_subject` is not accepted; production relays require a pinned operator certificate and the self-signed path is test-only"
                .to_owned(),
        ));
    }
    const RETIRED_FIELDS: &[(&[&str], &str)] = &[
        (&["handshake"], "identity_private_key_hex"),
        (&["vpn"], "helper_ticket_secret_hex"),
        (&["vpn"], "backend_bootstrap_secret_hex"),
        (&["compliance"], "hash_salt_hex"),
        (&["pow", "token"], "issuer_secret_key_hex"),
        (&["pow", "token"], "issuer_secret_key_path"),
    ];

    for &(object_path, field) in RETIRED_FIELDS {
        let mut current = value;
        let mut present = true;
        for segment in object_path {
            let Some(next) = current.as_object().and_then(|object| object.get(*segment)) else {
                present = false;
                break;
            };
            current = next;
        }
        if present
            && current
                .as_object()
                .is_some_and(|object| object.contains_key(field))
        {
            return Err(ConfigError::JsonAdmission(format!(
                "retired secret-bearing configuration field `{}.{field}` is not accepted",
                object_path.join(".")
            )));
        }
    }
    Ok(())
}

impl RelayConfig {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let mut data = read_bounded_trusted_config_file(
            path.as_ref(),
            RELAY_CONFIG_JSON_MAX_BYTES_V1,
            "relay configuration JSON",
        )?;
        let result = (|| {
            json::preflight_slice(&data, relay_config_json_preflight_limits_v1())
                .map_err(|error| ConfigError::JsonAdmission(error.to_string()))?;
            let value =
                norito::with_decode_limits_scope(RELAY_CONFIG_JSON_DECODE_LIMITS_V1, || {
                    json::from_slice(&data)
                })?;
            let value = SensitiveManifestJson(value);
            reject_retired_config_fields(&value.0)?;
            let mut config: RelayConfig =
                norito::with_decode_limits_scope(RELAY_CONFIG_JSON_DECODE_LIMITS_V1, || {
                    json::from_slice(&data)
                })?;
            config.validate()?;
            Ok(config)
        })();
        data.fill(0);
        std::hint::black_box(data.as_mut_slice());
        result
    }
    pub fn validate(&mut self) -> Result<(), ConfigError> {
        let tls = self.tls.get_or_insert_with(TlsConfig::default);
        tls.validate()?;
        self.listen_addr()?;
        let admin_addr = self.admin_addr()?;
        match (admin_addr, self.admin_auth_token_path.as_ref()) {
            (None, Some(_)) => {
                return Err(ConfigError::Admin(
                    "admin_auth_token_path requires admin_listen".to_string(),
                ));
            }
            (Some(addr), _) if !addr.ip().is_loopback() => {
                return Err(ConfigError::Admin(
                    "admin_listen must use a loopback address; expose observability through a separately authenticated and encrypted proxy".to_string(),
                ));
            }
            (Some(_), None) => {
                return Err(ConfigError::Admin(
                    "admin_listen requires admin_auth_token_path".to_string(),
                ));
            }
            (_, Some(path)) if path.as_os_str().is_empty() => {
                return Err(ConfigError::Admin(
                    "admin_auth_token_path must not be empty".to_string(),
                ));
            }
            _ => {}
        }
        if self.pow.is_none() {
            self.pow = Some(PowConfig::default());
        }
        if let Some(pow) = self.pow.as_mut() {
            pow.apply_defaults()?;
        }
        if self.padding.is_none() {
            self.padding = Some(PaddingConfig::default());
        }
        if let Some(padding) = self.padding.as_ref() {
            padding.validate()?;
        }
        if self.congestion.is_none() {
            self.congestion = Some(CongestionConfig::default());
        }
        if let Some(congestion) = self.congestion.as_mut() {
            congestion.validate()?;
        }
        if self.compliance.is_none() {
            self.compliance = Some(ComplianceConfig::default());
        }
        if let Some(compliance) = self.compliance.as_mut() {
            compliance.apply_defaults()?;
        }
        if self.incentives.is_none() {
            self.incentives = Some(IncentiveLogConfig::default());
        }
        if let Some(incentives) = self.incentives.as_mut() {
            incentives
                .validate()
                .map_err(|error| ConfigError::Incentive(error.to_string()))?;
        }
        if self.handshake.is_none() {
            self.handshake = Some(HandshakePolicy::default());
        }
        if let Some(policy) = self.handshake.as_mut() {
            policy.apply_defaults();
            policy.validate()?;
        }
        if self.privacy.is_none() {
            self.privacy = Some(PrivacyTelemetryConfig::default());
        }
        if let Some(privacy) = self.privacy.as_mut() {
            privacy.apply_defaults()?;
        }
        if let Some(guard) = self.guard_directory.as_mut() {
            guard.apply_defaults()?;
        }
        if let Some(constant_rate) = self.constant_rate_capability.as_ref() {
            if constant_rate.enabled
                && constant_rate.strict
                && self.constant_rate_profile != ConstantRateProfileName::Core
            {
                return Err(ConfigError::ConstantRateCapability(format!(
                    "strict constant-rate mode requires constant_rate_profile `core` (5 ms); configured profile `{}` is not compatible",
                    self.constant_rate_profile
                )));
            }
            constant_rate.validate()?;
        }
        self.exit_routing.validate()?;
        if let Some(vpn) = self.vpn.as_mut() {
            vpn.validate()?;
        }
        if self.vpn.as_ref().is_some_and(|vpn| vpn.enabled) {
            if self.mode != RelayMode::Exit {
                return Err(ConfigError::Vpn(
                    "vpn.enabled requires relay mode Exit".to_owned(),
                ));
            }
            let tls = self
                .tls
                .as_ref()
                .expect("TLS defaults applied before VPN validation");
            if tls.certificate_path.is_none() || tls.private_key_path.is_none() {
                return Err(ConfigError::Vpn(
                    "vpn.enabled requires persistent tls.certificate_path and tls.private_key_path"
                        .to_owned(),
                ));
            }
            let policy = self
                .handshake
                .as_ref()
                .expect("handshake defaults applied before VPN validation");
            if policy.certificate.is_none() {
                return Err(ConfigError::Vpn(
                    "vpn.enabled requires a verified handshake.certificate bundle".to_owned(),
                ));
            }
            if policy.descriptor_manifest_path.is_none() {
                return Err(ConfigError::Vpn(
                    "vpn.enabled requires a persistent relay identity key".to_owned(),
                ));
            }
            self.guard_directory.as_ref().ok_or_else(|| {
                ConfigError::Vpn(
                    "vpn.enabled requires an authenticated guard_directory snapshot".to_owned(),
                )
            })?;
        }
        #[cfg(not(test))]
        self.validate_production_transport()?;
        Ok(())
    }
    fn validate_production_transport(&self) -> Result<(), ConfigError> {
        let tls = self
            .tls
            .as_ref()
            .expect("TLS defaults are applied before production validation");
        if tls.certificate_path.is_none() || tls.private_key_path.is_none() {
            return Err(ConfigError::TlsPaths(
                "production relays require tls.certificate_path and tls.private_key_path"
                    .to_owned(),
            ));
        }
        let handshake = self
            .handshake
            .as_ref()
            .expect("handshake defaults are applied before production validation");
        if handshake.certificate.is_none() {
            return Err(ConfigError::Handshake(
                "production relays require a dual-signed handshake.certificate bundle".to_owned(),
            ));
        }
        if handshake.descriptor_manifest_path.is_none() {
            return Err(ConfigError::Handshake(
                "production relays require a private handshake.descriptor_manifest_path".to_owned(),
            ));
        }
        if self.guard_directory.is_none() {
            return Err(ConfigError::GuardDirectory(
                "production relays require an authenticated guard_directory snapshot and exact relay membership"
                    .to_owned(),
            ));
        }
        Ok(())
    }
    pub fn listen_addr(&self) -> Result<SocketAddr, ConfigError> {
        SocketAddr::from_str(&self.listen)
            .map_err(|_| ConfigError::InvalidAddress("listen".to_string(), self.listen.clone()))
    }
    pub fn admin_addr(&self) -> Result<Option<SocketAddr>, ConfigError> {
        match &self.admin_listen {
            Some(value) => SocketAddr::from_str(value).map(Some).map_err(|_| {
                ConfigError::InvalidAddress("admin_listen".to_string(), value.clone())
            }),
            None => Ok(None),
        }
    }
    pub fn admin_auth_token_path(&self) -> Option<&Path> {
        self.admin_auth_token_path.as_deref()
    }
    pub fn certificate_path(&self) -> Option<&Path> {
        self.tls
            .as_ref()
            .and_then(|tls| tls.certificate_path.as_deref())
    }
    pub fn private_key_path(&self) -> Option<&Path> {
        self.tls
            .as_ref()
            .and_then(|tls| tls.private_key_path.as_deref())
    }
    pub fn guard_directory_config(&self) -> Option<&GuardDirectoryConfig> {
        self.guard_directory.as_ref()
    }
    pub fn pow_config(&self) -> &PowConfig {
        self.pow
            .as_ref()
            .expect("pow defaults applied during validation")
    }
    pub fn padding_config(&self) -> &PaddingConfig {
        self.padding
            .as_ref()
            .expect("padding defaults applied during validation")
    }
    pub fn congestion_config(&self) -> &CongestionConfig {
        self.congestion
            .as_ref()
            .expect("congestion defaults applied during validation")
    }
    pub fn compliance_config(&self) -> &ComplianceConfig {
        self.compliance
            .as_ref()
            .expect("compliance defaults applied during validation")
    }
    pub fn handshake_policy(&self) -> &HandshakePolicy {
        self.handshake
            .as_ref()
            .expect("handshake defaults applied during validation")
    }
    pub fn incentive_log_config(&self) -> &IncentiveLogConfig {
        self.incentives
            .as_ref()
            .expect("incentive defaults applied during validation")
    }
    pub fn exit_routing_config(&self) -> &ExitRoutingConfig {
        &self.exit_routing
    }
    pub fn vpn_config(&self) -> Option<&VpnConfig> {
        self.vpn.as_ref()
    }
    pub fn privacy_config(&self) -> &PrivacyTelemetryConfig {
        self.privacy
            .as_ref()
            .expect("privacy defaults applied during validation")
    }
    pub fn constant_rate_profile(&self) -> ConstantRateProfileName {
        self.constant_rate_profile
    }
    pub fn constant_rate_capability(&self) -> Option<capability::ConstantRateCapability> {
        self.constant_rate_capability
            .as_ref()
            .filter(|cfg| cfg.enabled)
            .map(ConstantRateCapabilityConfig::capability)
    }
}
fn validate_grease_value_len(typ: u16, len: usize) -> Result<(), ConfigError> {
    if len > usize::from(u16::MAX) {
        return Err(ConfigError::Handshake(format!(
            "GREASE type {typ:04x} value length {len} exceeds u16::MAX"
        )));
    }
    Ok(())
}
/// Errors surfaced while parsing or validating configuration.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse configuration JSON: {0}")]
    Json(#[from] json::Error),
    #[error("configuration JSON admission failed: {0}")]
    JsonAdmission(String),
    #[error("invalid socket address for `{0}`: `{1}`")]
    InvalidAddress(String, String),
    #[error("invalid admin listener configuration: {0}")]
    Admin(String),
    #[error("invalid TLS configuration: {0}")]
    TlsPaths(String),
    #[error("invalid hex value for `{field}`: {kind}")]
    Hex { field: String, kind: FromHexError },
    #[error("handshake configuration error: {0}")]
    Handshake(String),
    #[error("descriptor manifest error at `{path}`: {message}")]
    DescriptorManifest { path: PathBuf, message: String },
    #[error("certificate error at `{path}`: {message}")]
    Certificate { path: PathBuf, message: String },
    #[error("compliance configuration error: {0}")]
    Compliance(String),
    #[error("puzzle configuration error: {0}")]
    Puzzle(String),
    #[error("admission quota configuration error: {0}")]
    Quota(String),
    #[error("token configuration error: {0}")]
    Token(String),
    #[error("exit routing configuration error: {0}")]
    Routing(String),
    #[error("ticket replay store error: {0}")]
    TicketReplayStore(String),
    #[error("emergency throttle configuration error: {0}")]
    EmergencyThrottle(String),
    #[error("privacy telemetry configuration error: {0}")]
    Privacy(String),
    #[error("padding configuration error: {0}")]
    Padding(String),
    #[error("constant-rate capability configuration error: {0}")]
    ConstantRateCapability(String),
    #[error("congestion configuration error: {0}")]
    Congestion(String),
    #[error("incentive configuration error: {0}")]
    Incentive(String),
    #[error("guard directory configuration error: {0}")]
    GuardDirectory(String),
    #[error("vpn configuration error: {0}")]
    Vpn(String),
}
pub(crate) fn parse_kem_id(id: &str) -> Option<capability::KemId> {
    match id {
        "ml-kem-512" => Some(capability::KemId::MlKem512),
        "ml-kem-768" => Some(capability::KemId::MlKem768),
        "ml-kem-1024" => Some(capability::KemId::MlKem1024),
        _ => None,
    }
}
pub(crate) fn parse_signature_id(id: &str) -> Option<capability::SignatureId> {
    match id {
        "dilithium3" => Some(capability::SignatureId::Dilithium3),
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    include!("config_tests.rs");

    #[cfg(windows)]
    #[test]
    fn ntfs_readers_require_absolute_single_link_inputs_and_exclude_writers() {
        use std::io::Write as _;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        let mut writer = iroha_fs::RetainedFile::create_new_private(&path).unwrap();
        writer.file_mut().write_all(b"data").unwrap();
        let read_private = |limit| read_bounded_private_regular_file(&path, limit, "secret");
        let read_config = |limit| read_bounded_trusted_config_file(&path, limit, "config");
        assert!(read_private(4).is_err());
        assert!(read_config(4).is_err());
        drop(writer.seal().unwrap());
        assert_eq!(read_private(4).unwrap().as_ref(), b"data");
        assert_eq!(read_config(4).unwrap(), b"data");
        for error in [read_private(3).unwrap_err(), read_config(3).unwrap_err()] {
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains("first-release limit is 3"));
        }
        for name in ["child/../secret", "secret::$DATA"] {
            let alias = dir.path().join(name);
            for error in [
                read_bounded_private_regular_file(&alias, 4, "secret").unwrap_err(),
                read_bounded_trusted_config_file(&alias, 4, "config").unwrap_err(),
            ] {
                assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            }
        }
        fs::hard_link(&path, dir.path().join("alias")).unwrap();
        for error in [
            read_private(4).unwrap_err(),
            read_config(4).unwrap_err(),
            read_bounded_private_regular_file(Path::new("secret"), 4, "secret").unwrap_err(),
            read_bounded_trusted_config_file(Path::new("config"), 4, "config").unwrap_err(),
        ] {
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        }
    }

    #[cfg(windows)]
    #[test]
    fn ntfs_private_inputs_require_protected_dacls_even_under_a_private_parent() {
        let dir = tempfile::tempdir().unwrap();
        let spool = dir.path().join("spool");
        assert!(trusted_private_directory_path(&spool, "spool").is_err());
        assert!(!spool.exists());
        iroha_fs::PrivateDirectory::open_or_create(&spool).unwrap();
        assert_eq!(
            trusted_private_directory_path(&spool, "spool").unwrap(),
            spool
        );
        let input = spool.join("inherited");
        fs::write(&input, b"config").unwrap();
        assert_eq!(
            read_bounded_trusted_config_file(&input, 6, "config").unwrap(),
            b"config"
        );
        assert_eq!(
            read_bounded_private_regular_file(&input, 6, "secret")
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::create_dir(spool.join("inherited-dir")).unwrap();
        assert_eq!(
            trusted_private_directory_path(&spool.join("inherited-dir"), "spool")
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[cfg(windows)]
    #[test]
    fn ambient_reader_rejects_replacement_with_identical_bytes() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let path = dir.path().join("input");
        let replacement = dir.path().join("replacement");
        fs::write(&path, b"same").unwrap();
        fs::write(&replacement, b"same").unwrap();
        let read = || read_bounded_direct_regular_file(&path, 4, "test artifact");
        assert_eq!(read().unwrap(), b"same");
        *BOUNDED_FILE_READ_REPLACEMENT.lock().unwrap() = Some((path.clone(), replacement));
        assert_eq!(read().unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[cfg(windows)]
    #[test]
    fn enabled_vpn_rejects_unsupported_host_before_opening_credentials() {
        let mut config = VpnConfig::default();
        config.validate().expect("VPN disabled by default");
        assert!(!vpn_runtime_available());
        config.enabled = true;
        assert!(matches!(
            VpnOverlay::try_from_config(config),
            Err(ConfigError::Vpn(message)) if message.contains("Unix socket peer UID and GID")
        ));
    }
}
