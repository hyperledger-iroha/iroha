use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use hex::FromHexError;
use iroha_crypto::soranet::token::{self, AdmissionToken, MintError, compute_issuer_fingerprint};
use iroha_fs::FileMetadata;
use norito::{
    DecodeLimits,
    json::{self, Value},
};
use rand::{CryptoRng, Rng};
use soranet_pq::MlDsaSuite;
#[cfg(any(unix, test))]
use std::fs;
#[cfg(unix)]
use std::io::Write as _;
use std::{
    collections::{HashSet, TryReserveError},
    fmt,
    fs::{File, OpenOptions},
    io::{self, Read as _},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime},
};
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
/// First-release maximum number of revoked token identifiers retained in one list.
///
/// This matches [`TokenConfig`](crate::config::TokenConfig)'s first-release
/// default replay-store capacity: the revocation side cannot admit more live
/// identifiers than the corresponding token replay corridor.
pub const REVOCATION_LIST_MAX_ENTRIES_V1: usize = 8_192;
const REVOCATION_TOKEN_ID_BYTES: usize = 32;
const REVOCATION_TOKEN_ID_HEX_BYTES: usize = REVOCATION_TOKEN_ID_BYTES * 2;
// A decoded ASCII byte can occupy six source bytes as `\uXXXX`; quotes add two.
const REVOCATION_LIST_MAX_ENCODED_STRING_BYTES_V1: usize = REVOCATION_TOKEN_ID_HEX_BYTES * 6 + 2;
const REVOCATION_LIST_MAX_TOTAL_STRING_BYTES_V1: usize =
    REVOCATION_LIST_MAX_ENTRIES_V1 * REVOCATION_TOKEN_ID_HEX_BYTES;
const REVOCATION_LIST_MAX_RETAINED_ID_BYTES_V1: usize =
    REVOCATION_LIST_MAX_ENTRIES_V1 * REVOCATION_TOKEN_ID_BYTES;
// Worst-case escaped strings occupy about 3.1 MiB. The 4 MiB corridor leaves
// bounded room for JSON whitespace while canonical producers emit under 1 MiB.
const REVOCATION_LIST_MAX_FILE_BYTES_V1: usize = 4 * 1024 * 1024;
const REVOCATION_LIST_MAX_NESTING_DEPTH_V1: usize = 2;
const REVOCATION_LIST_MAX_ALLOCATED_BYTES_V1: usize = 2 * 1024 * 1024;
const REVOCATION_LIST_CANONICAL_ENTRY_BYTES: usize = 70;
const REVOCATION_LIST_MAX_CANONICAL_BYTES_V1: usize =
    REVOCATION_LIST_MAX_ENTRIES_V1 * REVOCATION_LIST_CANONICAL_ENTRY_BYTES + 3;
const REVOCATION_LIST_DECODE_LIMITS_V1: DecodeLimits = DecodeLimits::new(
    REVOCATION_LIST_MAX_ENTRIES_V1,
    REVOCATION_TOKEN_ID_HEX_BYTES,
    REVOCATION_LIST_MAX_ENTRIES_V1,
    REVOCATION_LIST_MAX_ALLOCATED_BYTES_V1,
    REVOCATION_LIST_MAX_NESTING_DEPTH_V1,
);
const fn revocation_list_preflight_limits_v1() -> json::JsonPreflightLimits {
    json::JsonPreflightLimits::new(
        REVOCATION_LIST_MAX_FILE_BYTES_V1,
        REVOCATION_LIST_MAX_ENTRIES_V1 + 1,
        REVOCATION_LIST_MAX_ENCODED_STRING_BYTES_V1,
        REVOCATION_TOKEN_ID_HEX_BYTES,
        REVOCATION_LIST_MAX_TOTAL_STRING_BYTES_V1,
        REVOCATION_LIST_MAX_ENTRIES_V1,
        REVOCATION_LIST_MAX_ENTRIES_V1,
        0,
        REVOCATION_LIST_MAX_ENTRIES_V1,
        REVOCATION_LIST_MAX_NESTING_DEPTH_V1,
    )
}
#[cfg(windows)]
fn revocation_file_is_reparse_point(metadata: &FileMetadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}
#[cfg(not(windows))]
fn revocation_file_is_reparse_point(_metadata: &FileMetadata) -> bool {
    false
}
fn validate_revocation_file_metadata(
    metadata: &FileMetadata,
    expected_owner: Option<u32>,
) -> io::Result<()> {
    #[cfg(not(unix))]
    if expected_owner.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "revocation-list owner checks require Unix custody",
        ));
    }
    if metadata.file_type().is_symlink()
        || revocation_file_is_reparse_point(metadata)
        || !metadata.file_type().is_file()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "revocation list must be a direct regular file with a stable identity",
        ));
    }
    #[cfg(unix)]
    if let Some(owner) = expected_owner {
        use std::os::unix::fs::MetadataExt as _;
        if (metadata.uid() != owner && metadata.uid() != 0)
            || metadata.mode() & 0o022 != 0
            || metadata.nlink() != 1
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "revocation list must be owned by the current user or root, not group/world writable, and have exactly one link",
            ));
        }
    }
    Ok(())
}
#[cfg(unix)]
fn current_process_owner_uid() -> io::Result<u32> {
    use std::os::unix::fs::MetadataExt as _;
    Ok(tempfile::tempfile()?.metadata()?.uid())
}
#[cfg(unix)]
fn validate_revocation_parent(metadata: &FileMetadata, owner: u32) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    if metadata.file_type().is_symlink()
        || !metadata.file_type().is_dir()
        || (metadata.uid() != owner && metadata.uid() != 0)
        || metadata.mode() & 0o022 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "revocation-list parent must be a direct directory owned by the current user or root and not group/world writable",
        ));
    }
    Ok(())
}
#[cfg(unix)]
fn open_revocation_file_direct(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(iroha_primitives::fs::secure_no_follow_nonblocking_flags());
    options.open(path)
}
#[cfg(windows)]
fn open_revocation_file_direct(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    options.open(path)
}
#[cfg(not(any(unix, windows)))]
fn open_revocation_file_direct(_path: &Path) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "stable direct-file opens are unavailable on this platform",
    ))
}
#[cfg(unix)]
fn revocation_file_metadata_unchanged(left: &FileMetadata, right: &FileMetadata) -> bool {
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
fn revocation_file_metadata_unchanged(left: &FileMetadata, right: &FileMetadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    left.identity() == right.identity()
        && left.links() == right.links()
        && left.file_size() == right.file_size()
        && left.last_write_time() == right.last_write_time()
        && left.creation_time() == right.creation_time()
        && left.file_attributes() == right.file_attributes()
}
#[cfg(not(any(unix, windows)))]
fn revocation_file_metadata_unchanged(_left: &FileMetadata, _right: &FileMetadata) -> bool {
    false
}
#[cfg(test)]
static REVOCATION_FILE_READ_REPLACEMENT: std::sync::Mutex<
    Option<(std::path::PathBuf, std::path::PathBuf)>,
> = std::sync::Mutex::new(None);
#[cfg(test)]
fn replace_revocation_file_for_test(path: &Path) -> io::Result<()> {
    let replacement = {
        let mut hook = REVOCATION_FILE_READ_REPLACEMENT
            .lock()
            .expect("revocation file race hook lock");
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
fn read_revocation_file_bounded(path: &Path) -> io::Result<Option<Vec<u8>>> {
    #[cfg(unix)]
    let expected_owner = Some(current_process_owner_uid()?);
    #[cfg(not(unix))]
    let expected_owner = None;
    let before = match FileMetadata::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    validate_revocation_file_metadata(&before, expected_owner)?;
    let maximum_u64 = u64::try_from(REVOCATION_LIST_MAX_FILE_BYTES_V1)
        .expect("fixed revocation-list limit fits u64");
    if before.len() > maximum_u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "revocation list is {} bytes; first-release limit is {REVOCATION_LIST_MAX_FILE_BYTES_V1} bytes",
                before.len()
            ),
        ));
    }
    #[cfg(test)]
    replace_revocation_file_for_test(path)?;
    let mut file = open_revocation_file_direct(path)?;
    let opened = FileMetadata::of(&file)?;
    validate_revocation_file_metadata(&opened, expected_owner)?;
    if !revocation_file_metadata_unchanged(&before, &opened) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "revocation list changed between inspection and open",
        ));
    }
    let expected_len = usize::try_from(opened.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "revocation-list length is not representable on this host",
        )
    })?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(expected_len)
        .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
    bytes.resize(expected_len, 0);
    file.read_exact(&mut bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "revocation list changed length while being read",
            )
        } else {
            error
        }
    })?;
    let mut growth_probe = [0_u8; 1];
    if file.read(&mut growth_probe)? != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "revocation list grew while being read or exceeds its first-release limit",
        ));
    }
    let after_file = FileMetadata::of(&file)?;
    let after_path = FileMetadata::symlink_metadata(path)?;
    validate_revocation_file_metadata(&after_file, expected_owner)?;
    validate_revocation_file_metadata(&after_path, expected_owner)?;
    if !revocation_file_metadata_unchanged(&opened, &after_file)
        || !revocation_file_metadata_unchanged(&opened, &after_path)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "revocation list changed while being read",
        ));
    }
    Ok(Some(bytes))
}
#[cfg(unix)]
fn canonical_revocation_destination(path: &Path, owner: u32) -> io::Result<(PathBuf, File)> {
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "revocation-list path must name a file",
        )
    })?;
    let configured_parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = fs::canonicalize(configured_parent)?;
    let named = FileMetadata::symlink_metadata(&parent)?;
    validate_revocation_parent(&named, owner)?;
    let opened = File::open(&parent)?;
    let opened_metadata = FileMetadata::of(&opened)?;
    validate_revocation_parent(&opened_metadata, owner)?;
    if named.identity() != opened_metadata.identity() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "revocation-list parent changed while being opened",
        ));
    }
    Ok((parent.join(file_name), opened))
}
#[cfg(unix)]
fn revocation_lock_path(destination: &Path) -> io::Result<PathBuf> {
    let mut file_name = destination
        .file_name()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "revocation-list path must name a file",
            )
        })?
        .to_os_string();
    file_name.push(".lock");
    Ok(destination.with_file_name(file_name))
}
#[cfg(unix)]
fn validate_revocation_lock_metadata(metadata: &FileMetadata, owner: u32) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    validate_revocation_file_metadata(metadata, Some(owner))?;
    if metadata.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "revocation-list lock must be owner-private",
        ));
    }
    Ok(())
}
// A new empty lock can become visible before its creator finishes the open.
// On macOS that final step can advance ctime alone. The lock carries no list
// data. Verify the original identity and custody on every lock observation.
// The revocation list itself still requires an exact ctime match.
#[cfg(unix)]
fn revocation_lock_metadata_matches(before: &FileMetadata, opened: &FileMetadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    revocation_file_metadata_unchanged(before, opened)
        || (before.len() == 0
            && opened.len() == 0
            && before.identity() == opened.identity()
            && before.mode() == opened.mode()
            && before.uid() == opened.uid()
            && before.gid() == opened.gid()
            && before.nlink() == opened.nlink()
            && before.mtime() == opened.mtime()
            && before.mtime_nsec() == opened.mtime_nsec())
}
#[cfg(unix)]
struct RevocationFileLock {
    file: File,
    path: PathBuf,
    parent: File,
    parent_path: PathBuf,
    owner: u32,
}
#[cfg(unix)]
impl RevocationFileLock {
    fn acquire(path: &Path) -> io::Result<(PathBuf, Self)> {
        use std::os::unix::fs::OpenOptionsExt as _;

        let owner = current_process_owner_uid()?;
        let (destination, parent) = canonical_revocation_destination(path, owner)?;
        let parent_path = destination
            .parent()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "revocation-list destination has no parent",
                )
            })?
            .to_path_buf();
        let parent_opened = FileMetadata::of(&parent)?;
        let parent_named = FileMetadata::symlink_metadata(&parent_path)?;
        validate_revocation_parent(&parent_opened, owner)?;
        validate_revocation_parent(&parent_named, owner)?;
        if parent_opened.identity() != parent_named.identity() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "revocation-list parent changed before lock acquisition",
            ));
        }

        let lock_path = revocation_lock_path(&destination)?;
        let before = match FileMetadata::symlink_metadata(&lock_path) {
            Ok(metadata) => {
                validate_revocation_lock_metadata(&metadata, owner)?;
                Some(metadata)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(iroha_primitives::fs::secure_no_follow_nonblocking_flags())
            .open(&lock_path)?;
        let opened = FileMetadata::of(&file)?;
        validate_revocation_lock_metadata(&opened, owner)?;
        if before
            .as_ref()
            .is_some_and(|metadata| !revocation_lock_metadata_matches(metadata, &opened))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "revocation-list lock changed while being opened",
            ));
        }
        let named = FileMetadata::symlink_metadata(&lock_path)?;
        validate_revocation_lock_metadata(&named, owner)?;
        if !revocation_lock_metadata_matches(&opened, &named) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "revocation-list lock path does not name the opened lock",
            ));
        }
        file.lock()?;
        let guard = Self {
            file,
            path: lock_path,
            parent,
            parent_path,
            owner,
        };
        guard.validate()?;
        Ok((destination, guard))
    }

    fn validate(&self) -> io::Result<()> {
        let opened = FileMetadata::of(&self.file)?;
        let named = FileMetadata::symlink_metadata(&self.path)?;
        validate_revocation_lock_metadata(&opened, self.owner)?;
        validate_revocation_lock_metadata(&named, self.owner)?;
        if !revocation_lock_metadata_matches(&opened, &named) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "revocation-list lock changed during the transaction",
            ));
        }
        let parent_opened = FileMetadata::of(&self.parent)?;
        let parent_named = FileMetadata::symlink_metadata(&self.parent_path)?;
        validate_revocation_parent(&parent_opened, self.owner)?;
        validate_revocation_parent(&parent_named, self.owner)?;
        if parent_opened.identity() != parent_named.identity() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "revocation-list parent changed during the transaction",
            ));
        }
        Ok(())
    }
}
/// Give `file` the group and mode of the list it replaces.
///
/// An administrator edits the list, but the relay reads it under its own account. Without this
/// step, the first revocation would leave a file that only the administrator can read, and the
/// relay would refuse every token.
#[cfg(unix)]
fn keep_revocation_file_access(file: &File, replaced: &FileMetadata) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, fchown};
    if FileMetadata::of(file)?.gid() != replaced.gid() {
        fchown(file, None, Some(replaced.gid())).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("cannot keep the group of the revocation list: {error}"),
            )
        })?;
    }
    file.set_permissions(fs::Permissions::from_mode(replaced.mode() & 0o777))
}
#[cfg(unix)]
fn write_revocation_file_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > REVOCATION_LIST_MAX_FILE_BYTES_V1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "revocation-list output exceeds its first-release byte limit",
        ));
    }
    let owner = current_process_owner_uid()?;
    let (destination, parent) = canonical_revocation_destination(path, owner)?;
    let replaced = match FileMetadata::symlink_metadata(&destination) {
        Ok(metadata) => {
            validate_revocation_file_metadata(&metadata, Some(owner))?;
            Some(metadata)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let parent_before = FileMetadata::of(&parent)?;
    validate_revocation_parent(&parent_before, owner)?;
    let destination_parent = destination.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "revocation-list destination has no parent",
        )
    })?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".soranet-revocations-")
        .tempfile_in(destination_parent)?;
    validate_revocation_file_metadata(&FileMetadata::of(temporary.as_file())?, Some(owner))?;
    temporary.write_all(bytes)?;
    temporary.flush()?;
    if let Some(replaced) = &replaced {
        keep_revocation_file_access(temporary.as_file(), replaced)?;
    }
    temporary.as_file().sync_all()?;
    let persisted = temporary
        .persist(&destination)
        .map_err(|error| error.error)?;
    let persisted_metadata = FileMetadata::of(&persisted)?;
    let named = FileMetadata::symlink_metadata(&destination)?;
    validate_revocation_file_metadata(&persisted_metadata, Some(owner))?;
    validate_revocation_file_metadata(&named, Some(owner))?;
    if !revocation_file_metadata_unchanged(&persisted_metadata, &named) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "revocation-list destination changed while being persisted",
        ));
    }
    parent.sync_all()?;
    let parent_after = FileMetadata::of(&parent)?;
    validate_revocation_parent(&parent_after, owner)?;
    if parent_before.identity() != parent_after.identity() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "revocation-list parent changed while being persisted",
        ));
    }
    Ok(())
}
#[cfg(not(unix))]
fn write_revocation_file_atomic(_path: &Path, _bytes: &[u8]) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "durable revocation-list writes require Unix owner/mode/link custody checks",
    ))
}
/// Request parameters for minting an admission token.
pub struct MintRequest<'a> {
    /// ML-DSA suite used for signing.
    pub suite: MlDsaSuite,
    /// Issuer public key bytes.
    pub issuer_public_key: &'a [u8],
    /// Issuer secret key bytes.
    pub issuer_secret_key: &'a [u8],
    /// Relay identifier bound to the token.
    pub relay_id: [u8; 32],
    /// Resume transcript hash bound to the token.
    pub transcript_hash: [u8; 32],
    /// Token activation time.
    pub issued_at: SystemTime,
    /// Token expiry time.
    pub expires_at: SystemTime,
    /// Token flags (reserved for future use).
    pub flags: u8,
}
/// Metadata derived from a decoded admission token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenMetadata {
    pub token_id: [u8; 32],
    pub issuer_fingerprint: [u8; 32],
    pub relay_id: [u8; 32],
    pub transcript_hash: [u8; 32],
    pub issued_at: SystemTime,
    pub expires_at: SystemTime,
    pub flags: u8,
    pub signature_len: usize,
}
impl TokenMetadata {
    /// Compute the configured TTL for this token.
    #[must_use]
    pub fn ttl(&self) -> Duration {
        match self.expires_at.duration_since(self.issued_at) {
            Ok(ttl) => ttl,
            Err(_) => Duration::ZERO,
        }
    }
    fn issued_at_iso(&self) -> String {
        OffsetDateTime::from(self.issued_at)
            .format(&Rfc3339)
            .expect("RFC3339 format")
    }
    fn expires_at_iso(&self) -> String {
        OffsetDateTime::from(self.expires_at)
            .format(&Rfc3339)
            .expect("RFC3339 format")
    }
}
/// Minted token bundle containing the raw token and derived metadata.
pub struct TokenBundle {
    pub token: AdmissionToken,
    pub metadata: TokenMetadata,
}
impl TokenBundle {
    /// Create a bundle from a freshly minted or decoded token.
    fn new(token: AdmissionToken) -> Result<Self, TokenToolError> {
        let issued_at = token
            .checked_issued_at()
            .ok_or(TokenToolError::TimestampOutOfRange {
                field: "issued_at",
                value: token.issued_at(),
            })?;
        let expires_at = token
            .checked_expires_at()
            .ok_or(TokenToolError::TimestampOutOfRange {
                field: "expires_at",
                value: token.expires_at(),
            })?;
        let metadata = TokenMetadata {
            token_id: token.token_id(),
            issuer_fingerprint: *token.issuer_fingerprint(),
            relay_id: *token.relay_id(),
            transcript_hash: *token.transcript_hash(),
            issued_at,
            expires_at,
            flags: token.flags(),
            signature_len: token.signature().len(),
        };
        Ok(Self { token, metadata })
    }
    /// Serialise bundle details into a JSON value using Norito helpers.
    ///
    /// The canonical JSON form emits one bearer representation (base64)
    /// instead of duplicating the same secret in hexadecimal.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let base64 = encode_token_base64(&self.token);
        let ttl = self.metadata.ttl().as_secs();
        let mut object = json::Map::new();
        object.insert("token_base64".into(), Value::from(base64));
        object.insert(
            "token_id_hex".into(),
            Value::from(hex::encode(self.metadata.token_id)),
        );
        object.insert(
            "issuer_fingerprint_hex".into(),
            Value::from(hex::encode(self.metadata.issuer_fingerprint)),
        );
        object.insert(
            "relay_id_hex".into(),
            Value::from(hex::encode(self.metadata.relay_id)),
        );
        object.insert(
            "transcript_hash_hex".into(),
            Value::from(hex::encode(self.metadata.transcript_hash)),
        );
        object.insert(
            "issued_at".into(),
            Value::from(self.metadata.issued_at_iso()),
        );
        object.insert(
            "expires_at".into(),
            Value::from(self.metadata.expires_at_iso()),
        );
        object.insert("ttl_secs".into(), Value::from(ttl));
        object.insert("flags".into(), Value::from(self.metadata.flags));
        object.insert(
            "signature_len".into(),
            Value::from(self.metadata.signature_len as u64),
        );
        Value::Object(object)
    }
}
/// Persistent revocation list backed by a JSON document.
#[derive(Debug, Clone, Default)]
pub struct RevocationList {
    // Sorted storage preserves the BTreeSet iteration contract without one
    // allocator call per hostile input entry.
    entries: Vec<[u8; REVOCATION_TOKEN_ID_BYTES]>,
}
impl RevocationList {
    /// Load the list that a verifier enforces and an operator extends.
    ///
    /// # Errors
    ///
    /// Also fails when the file is missing or empty. Otherwise a lost file would silently make
    /// every revoked token valid again, and so would the next revocation that replaced it.
    pub fn load(path: &Path) -> Result<Self, TokenToolError> {
        match read_revocation_file_bounded(path)? {
            Some(bytes) if !bytes.is_empty() => Self::decode(&bytes),
            _ => Err(TokenToolError::RevocationMissing),
        }
    }
    fn decode(bytes: &[u8]) -> Result<Self, TokenToolError> {
        let profile = json::preflight_slice(bytes, revocation_list_preflight_limits_v1())
            .map_err(TokenToolError::RevocationPreflight)?;
        validate_revocation_profile(profile)?;
        norito::with_decode_limits_scope(REVOCATION_LIST_DECODE_LIMITS_V1, || {
            decode_revocation_list(bytes, profile.root_container_entries())
        })
    }
    /// Whether the list names the token.
    #[must_use]
    pub fn contains(&self, token_id: &[u8; 32]) -> bool {
        self.entries.binary_search(token_id).is_ok()
    }
    /// Persist the revocation list to disk.
    fn write(&self, path: &Path) -> Result<(), TokenToolError> {
        let bytes = self.to_canonical_json_bytes()?;
        write_revocation_file_atomic(path, &bytes)?;
        Ok(())
    }
    /// Atomically insert and durably persist one token identifier.
    ///
    /// A stable owner-private sibling lock serializes the complete
    /// read-modify-replace transaction so concurrent revocations cannot lose an
    /// update. The list must exist: `RevocationMissing` reports a wrong path or a lost list.
    pub fn insert_durable(path: &Path, token_id: [u8; 32]) -> Result<bool, TokenToolError> {
        #[cfg(unix)]
        {
            let (destination, lock) = RevocationFileLock::acquire(path)?;
            let mut list = Self::load(&destination)?;
            let inserted = list.insert(token_id)?;
            if inserted {
                list.write(&destination)?;
            }
            lock.validate()?;
            Ok(inserted)
        }
        #[cfg(not(unix))]
        {
            let _ = (path, token_id);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "durable revocation updates require Unix owner/mode/link custody checks",
            )
            .into())
        }
    }
    /// Insert a token identifier under the first-release entry cap.
    ///
    /// Returns `Ok(false)` only when the identifier is already present. Resource
    /// refusal is reported as an error so callers cannot mistake a failed
    /// revocation for an already-durable duplicate.
    pub fn insert(&mut self, token_id: [u8; 32]) -> Result<bool, TokenToolError> {
        let position = match self.entries.binary_search(&token_id) {
            Ok(_) => return Ok(false),
            Err(position) => position,
        };
        if self.entries.len() >= REVOCATION_LIST_MAX_ENTRIES_V1 {
            return Err(TokenToolError::RevocationCapacity {
                actual: self.entries.len().saturating_add(1),
                maximum: REVOCATION_LIST_MAX_ENTRIES_V1,
            });
        }
        self.entries
            .try_reserve(1)
            .map_err(|source| TokenToolError::RevocationAllocation {
                context: "token identifier insertion",
                source,
            })?;
        self.entries.insert(position, token_id);
        Ok(true)
    }
    /// Return the current entries sorted lexicographically.
    pub fn entries(&self) -> impl Iterator<Item = &[u8; 32]> {
        self.entries.iter()
    }
    fn to_canonical_json_bytes(&self) -> Result<Vec<u8>, TokenToolError> {
        if self.entries.len() > REVOCATION_LIST_MAX_ENTRIES_V1 {
            return Err(TokenToolError::RevocationCapacity {
                actual: self.entries.len(),
                maximum: REVOCATION_LIST_MAX_ENTRIES_V1,
            });
        }
        let expected_len = if self.entries.is_empty() {
            3
        } else {
            self.entries
                .len()
                .checked_mul(REVOCATION_LIST_CANONICAL_ENTRY_BYTES)
                .and_then(|length| length.checked_add(3))
                .ok_or(TokenToolError::RevocationCapacity {
                    actual: self.entries.len(),
                    maximum: REVOCATION_LIST_MAX_ENTRIES_V1,
                })?
        };
        if expected_len > REVOCATION_LIST_MAX_CANONICAL_BYTES_V1 {
            return Err(TokenToolError::RevocationCapacity {
                actual: self.entries.len(),
                maximum: REVOCATION_LIST_MAX_ENTRIES_V1,
            });
        }
        let mut output = Vec::new();
        output.try_reserve_exact(expected_len).map_err(|source| {
            TokenToolError::RevocationAllocation {
                context: "canonical JSON output",
                source,
            }
        })?;
        if self.entries.is_empty() {
            output.extend_from_slice(b"[]\n");
            return Ok(output);
        }
        // Token IDs contain only lowercase hexadecimal bytes, so this bounded
        // renderer exactly matches Norito's pretty JSON array layout without
        // materialising a second `Vec<String>` or `Value` tree.
        output.push(b'[');
        for (index, id) in self.entries.iter().enumerate() {
            if index != 0 {
                output.push(b',');
            }
            output.extend_from_slice(b"\n  \"");
            append_token_id_hex(&mut output, id);
            output.push(b'"');
        }
        output.extend_from_slice(b"\n]\n");
        debug_assert_eq!(output.len(), expected_len);
        Ok(output)
    }
}
/// Time between two attempts to read a list that could not be read.
const REVOCATION_RETRY_PAUSE: Duration = Duration::from_secs(1);
/// Revocation list of a running verifier, which follows changes of its file.
///
/// While the file cannot be read, [`Self::refresh`] fails and the caller must refuse tokens.
pub struct RevocationFile {
    path: PathBuf,
    refresh: Duration,
    state: Mutex<RevocationFileState>,
}
struct RevocationFileState {
    list: RevocationList,
    attempted_at: Instant,
    readable: bool,
}
impl fmt::Debug for RevocationFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RevocationFile")
            .field("path", &self.path)
            .field("refresh", &self.refresh)
            .finish_non_exhaustive()
    }
}
impl RevocationFile {
    /// Read the list for the first time.
    ///
    /// # Errors
    ///
    /// Fails when the file is missing, empty, malformed or not in safe custody.
    pub fn open(path: PathBuf, refresh: Duration) -> Result<Self, TokenToolError> {
        let list = RevocationList::load(&path)?;
        Ok(Self {
            path,
            refresh,
            state: Mutex::new(RevocationFileState {
                list,
                attempted_at: Instant::now(),
                readable: true,
            }),
        })
    }
    /// Path of the list.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Read the list again when it is due.
    ///
    /// # Errors
    ///
    /// Returns the cause when this call could not read the file, and
    /// [`TokenToolError::RevocationUnavailable`] for calls until the next attempt.
    pub fn refresh(&self, now: Instant) -> Result<(), TokenToolError> {
        let mut state = self.state();
        let pause = if state.readable {
            self.refresh
        } else {
            REVOCATION_RETRY_PAUSE
        };
        if now.saturating_duration_since(state.attempted_at) < pause {
            return if state.readable {
                Ok(())
            } else {
                Err(TokenToolError::RevocationUnavailable)
            };
        }
        state.attempted_at = now;
        state.readable = false;
        state.list = RevocationList::load(&self.path)?;
        state.readable = true;
        Ok(())
    }
    /// Whether the list, as last read, names the token.
    #[must_use]
    pub fn contains(&self, token_id: &[u8; 32]) -> bool {
        self.state().list.contains(token_id)
    }
    /// Token identifiers of the list as last read.
    #[must_use]
    pub fn token_ids(&self) -> Vec<[u8; 32]> {
        self.state().list.entries.clone()
    }
    /// Every change of the state is complete before anything can panic.
    fn state(&self) -> MutexGuard<'_, RevocationFileState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
fn validate_revocation_profile(profile: json::JsonPreflightProfile) -> Result<(), TokenToolError> {
    if profile.arrays() != 1
        || profile.objects() != 0
        || profile.array_entries() != profile.root_container_entries()
        || profile.values() != profile.root_container_entries().saturating_add(1)
    {
        return Err(TokenToolError::RevocationAdmission(
            "revocation list must be one flat JSON array of token-id strings",
        ));
    }
    let retained_bytes = profile
        .root_container_entries()
        .checked_mul(REVOCATION_TOKEN_ID_BYTES)
        .ok_or(TokenToolError::RevocationCapacity {
            actual: profile.root_container_entries(),
            maximum: REVOCATION_LIST_MAX_ENTRIES_V1,
        })?;
    if retained_bytes > REVOCATION_LIST_MAX_RETAINED_ID_BYTES_V1 {
        return Err(TokenToolError::RevocationCapacity {
            actual: profile.root_container_entries(),
            maximum: REVOCATION_LIST_MAX_ENTRIES_V1,
        });
    }
    Ok(())
}
fn decode_revocation_list(
    bytes: &[u8],
    entry_count: usize,
) -> Result<RevocationList, TokenToolError> {
    let input =
        std::str::from_utf8(bytes).map_err(|_| TokenToolError::Json(json::Error::InvalidUtf8))?;
    let mut parser = json::Parser::new(input);
    parser.expect(b'[')?;
    let mut entries = Vec::new();
    entries.try_reserve_exact(entry_count).map_err(|source| {
        TokenToolError::RevocationAllocation {
            context: "decoded token identifiers",
            source,
        }
    })?;
    let mut seen = HashSet::new();
    seen.try_reserve(entry_count)
        .map_err(|source| TokenToolError::RevocationAllocation {
            context: "duplicate detection",
            source,
        })?;
    for index in 0..entry_count {
        if index != 0 {
            parser.expect(b',')?;
        }
        let value = parser.parse_string()?;
        let id = parse_revocation_token_id(&value)?;
        if !seen.insert(id) {
            return Err(TokenToolError::DuplicateRevocation {
                index,
                token_id_hex: value,
            });
        }
        entries.push(id);
    }
    parser.expect(b']')?;
    parser.skip_ws();
    if !parser.eof() {
        return Err(TokenToolError::RevocationAdmission(
            "revocation list contains trailing JSON data",
        ));
    }
    entries.sort_unstable();
    Ok(RevocationList { entries })
}
fn parse_revocation_token_id(
    value: &str,
) -> Result<[u8; REVOCATION_TOKEN_ID_BYTES], TokenToolError> {
    if !value.len().is_multiple_of(2) {
        return Err(TokenToolError::Hex {
            field: "revocation_list",
            error: FromHexError::OddLength,
        });
    }
    for (index, byte) in value.bytes().enumerate() {
        if !matches!(byte, b'0'..=b'9' | b'a'..=b'f') {
            return Err(TokenToolError::Hex {
                field: "revocation_list",
                error: FromHexError::InvalidHexCharacter {
                    c: char::from(byte),
                    index,
                },
            });
        }
    }
    let actual = value.len() / 2;
    if actual != REVOCATION_TOKEN_ID_BYTES {
        return Err(TokenToolError::InvalidLength {
            field: "revocation_list",
            expected: REVOCATION_TOKEN_ID_BYTES,
            actual,
        });
    }
    let mut id = [0_u8; REVOCATION_TOKEN_ID_BYTES];
    hex::decode_to_slice(value, &mut id).map_err(|error| TokenToolError::Hex {
        field: "revocation_list",
        error,
    })?;
    Ok(id)
}
fn append_token_id_hex(output: &mut Vec<u8>, id: &[u8; REVOCATION_TOKEN_ID_BYTES]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in id {
        let byte = *byte;
        output.push(HEX[usize::from(byte >> 4)]);
        output.push(HEX[usize::from(byte & 0x0f)]);
    }
}
/// Errors surfaced by token tooling helpers.
#[derive(Debug, Error)]
pub enum TokenToolError {
    #[error("invalid hex for {field}: {error}")]
    Hex {
        field: &'static str,
        #[source]
        error: FromHexError,
    },
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] json::Error),
    #[error("revocation-list JSON preflight failed: {0}")]
    RevocationPreflight(#[source] json::JsonPreflightError),
    #[error("revocation-list JSON admission failed: {0}")]
    RevocationAdmission(&'static str),
    #[error(
        "the revocation list is missing or empty; restore a lost list with every token that is \
         still revoked (a list without entries contains `[]`)"
    )]
    RevocationMissing,
    #[error("the revocation list could not be read and is not due for another attempt")]
    RevocationUnavailable,
    #[error("revocation list contains {actual} entries; first-release limit is {maximum}")]
    RevocationCapacity { actual: usize, maximum: usize },
    #[error("failed to allocate bounded revocation-list storage for {context}: {source}")]
    RevocationAllocation {
        context: &'static str,
        #[source]
        source: TryReserveError,
    },
    #[error("base64 decode error: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("RFC3339 parse error for {field}: {error}")]
    TimeParse {
        field: &'static str,
        #[source]
        error: time::error::Parse,
    },
    #[error("token mint error: {0}")]
    Mint(#[from] MintError),
    #[error("token decode error: {0}")]
    Decode(#[from] token::DecodeError),
    #[error("issued_at must be earlier than expires_at")]
    InvalidTemporalBounds,
    #[error("{field} timestamp {value} is out of range for system time")]
    TimestampOutOfRange { field: &'static str, value: u64 },
    #[error("expected {expected} bytes for {field}, got {actual}")]
    InvalidLength {
        field: &'static str,
        expected: usize,
        actual: usize,
    },
    #[error("duplicate token id in revocation list at index {index}: {token_id_hex}")]
    DuplicateRevocation { index: usize, token_id_hex: String },
}
/// Mint a token bundle using the provided RNG.
pub fn mint_token<R: Rng + CryptoRng>(
    request: &MintRequest<'_>,
    rng: &mut R,
) -> Result<TokenBundle, TokenToolError> {
    ensure_temporal_bounds(request.issued_at, request.expires_at)?;
    let fingerprint = compute_issuer_fingerprint(request.issuer_public_key);
    let token = AdmissionToken::mint(
        request.suite,
        request.issuer_secret_key,
        fingerprint,
        request.relay_id,
        request.transcript_hash,
        request.issued_at,
        request.expires_at,
        request.flags,
        rng,
    )?;
    TokenBundle::new(token)
}
/// Decode a token frame and collect metadata.
pub fn inspect_token(bytes: &[u8]) -> Result<TokenBundle, TokenToolError> {
    let token = AdmissionToken::decode(bytes)?;
    TokenBundle::new(token)
}
/// Decode a base64 or hexadecimal token string.
#[cfg(test)]
pub fn decode_token_string(input: &str) -> Result<Vec<u8>, TokenToolError> {
    let trimmed = input.trim();
    let is_hex_candidate = trimmed.len().is_multiple_of(2)
        && !trimmed.is_empty()
        && trimmed.chars().all(|c| c.is_ascii_hexdigit());
    if is_hex_candidate {
        let bytes = parse_hex_bytes(trimmed, "token_hex")?;
        return Ok(bytes);
    }
    let decoded = BASE64.decode(trimmed).map_err(TokenToolError::Base64)?;
    Ok(decoded)
}
/// Parse an RFC3339 timestamp into `SystemTime`.
pub fn parse_rfc3339(value: &str, field: &'static str) -> Result<SystemTime, TokenToolError> {
    let dt = OffsetDateTime::parse(value, &Rfc3339)
        .map_err(|error| TokenToolError::TimeParse { field, error })?;
    Ok(SystemTime::from(dt))
}
/// Encode a token frame as base64.
#[must_use]
pub fn encode_token_base64(token: &AdmissionToken) -> String {
    let mut encoded = token.encode();
    let output = BASE64.encode(&encoded);
    crate::config::clear_sensitive_bytes(&mut encoded);
    output
}
/// Encode a token frame as hexadecimal.
#[must_use]
pub fn encode_token_hex(token: &AdmissionToken) -> String {
    let mut encoded = token.encode();
    let output = hex::encode(&encoded);
    crate::config::clear_sensitive_bytes(&mut encoded);
    output
}
/// Read the token identifiers of a list that must exist.
pub fn read_revocation_file(path: &Path) -> Result<Vec<[u8; 32]>, TokenToolError> {
    Ok(RevocationList::load(path)?.entries)
}
fn ensure_temporal_bounds(start: SystemTime, end: SystemTime) -> Result<(), TokenToolError> {
    if end <= start {
        return Err(TokenToolError::InvalidTemporalBounds);
    }
    Ok(())
}
pub fn parse_hex_array<const N: usize>(
    value: &str,
    field: &'static str,
) -> Result<[u8; N], TokenToolError> {
    let bytes = hex::decode(value).map_err(|error| TokenToolError::Hex { field, error })?;
    if bytes.len() != N {
        return Err(TokenToolError::InvalidLength {
            field,
            expected: N,
            actual: bytes.len(),
        });
    }
    let mut array = [0u8; N];
    array.copy_from_slice(&bytes);
    Ok(array)
}
pub fn parse_hex_bytes(value: &str, field: &'static str) -> Result<Vec<u8>, TokenToolError> {
    hex::decode(value).map_err(|error| TokenToolError::Hex { field, error })
}
#[cfg(test)]
mod tests {
    use super::*;
    use rand::{SeedableRng, rngs::StdRng};
    use soranet_pq::generate_mldsa_keypair_from_os as generate_mldsa_keypair;
    use std::time::UNIX_EPOCH;
    use tempfile::tempdir;
    const RELAY_ID: [u8; 32] = [0x45; 32];
    const TRANSCRIPT: [u8; 32] = [0xAB; 32];
    fn revocation_id(index: usize) -> [u8; REVOCATION_TOKEN_ID_BYTES] {
        let mut id = [0_u8; REVOCATION_TOKEN_ID_BYTES];
        id[REVOCATION_TOKEN_ID_BYTES - 8..].copy_from_slice(
            &u64::try_from(index)
                .expect("test index fits u64")
                .to_be_bytes(),
        );
        id
    }
    fn encoded_token_with_times(issued_at: u64, expires_at: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"SNTK");
        bytes.push(AdmissionToken::VERSION);
        bytes.push(0);
        bytes.extend_from_slice(&issued_at.to_be_bytes());
        bytes.extend_from_slice(&expires_at.to_be_bytes());
        bytes.extend_from_slice(&RELAY_ID);
        bytes.extend_from_slice(&TRANSCRIPT);
        bytes.extend_from_slice(&[0xAA; 16]);
        bytes.extend_from_slice(&[0xBB; 32]);
        bytes.extend_from_slice(&1u16.to_be_bytes());
        bytes.push(0xCC);
        bytes
    }
    #[test]
    fn mint_and_inspect_round_trip() {
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44).expect("keypair");
        let issued_at = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let expires_at = issued_at + Duration::from_secs(600);
        let mut rng = StdRng::seed_from_u64(0xDEADBEEF);
        let request = MintRequest {
            suite: MlDsaSuite::MlDsa44,
            issuer_public_key: keypair.public_key(),
            issuer_secret_key: keypair.secret_key(),
            relay_id: RELAY_ID,
            transcript_hash: TRANSCRIPT,
            issued_at,
            expires_at,
            flags: 0,
        };
        let bundle = mint_token(&request, &mut rng).expect("mint");
        assert_eq!(bundle.metadata.relay_id, RELAY_ID);
        assert_eq!(bundle.metadata.transcript_hash, TRANSCRIPT);
        assert_eq!(bundle.metadata.flags, 0);
        assert_eq!(bundle.metadata.ttl(), Duration::from_secs(600));
        let encoded = bundle.token.encode();
        let decoded = inspect_token(&encoded).expect("inspect");
        assert_eq!(bundle.metadata, decoded.metadata);
        let json = bundle.to_json();
        assert!(json.get("token_base64").is_some());
        assert!(json.get("token_hex").is_none());
    }
    #[test]
    fn inspect_rejects_unrepresentable_token_timestamps_without_panic() {
        let err = match inspect_token(&encoded_token_with_times(10, u64::MAX)) {
            Ok(_) => panic!("unrepresentable expires_at should fail closed"),
            Err(err) => err,
        };
        match err {
            TokenToolError::Decode(token::DecodeError::TimestampOutOfRange { field, value }) => {
                assert_eq!(field, "expires_at");
                assert_eq!(value, u64::MAX);
            }
            other => panic!("expected timestamp decode error, got {other:?}"),
        }
    }
    #[test]
    fn a_verifier_refuses_a_missing_or_empty_revocation_file() {
        let dir = tempdir().expect("tmp");
        let path = dir.path().join("revocations.json");
        let open = || RevocationFile::open(path.clone(), Duration::from_secs(30));
        assert!(matches!(open(), Err(TokenToolError::RevocationMissing)));
        fs::write(&path, b"").expect("write empty file");
        assert!(matches!(open(), Err(TokenToolError::RevocationMissing)));
        fs::write(&path, b"[]\n").expect("write empty list");
        assert!(open().expect("empty list").token_ids().is_empty());
    }
    #[cfg(unix)]
    #[test]
    fn a_revocation_file_is_followed_and_blocks_tokens_while_unreadable() {
        let revoked = [0x11; 32];
        let dir = tempdir().expect("tmp");
        let path = dir.path().join("revocations.json");
        fs::write(&path, b"[]\n").expect("write empty list");
        let start = Instant::now();
        let file =
            RevocationFile::open(path.clone(), Duration::from_secs(30)).expect("open empty list");

        RevocationList::insert_durable(&path, revoked).expect("revoke");
        file.refresh(start + Duration::from_secs(20))
            .expect("not due");
        assert!(!file.contains(&revoked));
        file.refresh(start + Duration::from_secs(60)).expect("due");
        assert!(file.contains(&revoked));

        fs::remove_file(&path).expect("remove list");
        let lost = start + Duration::from_secs(120);
        assert!(matches!(
            file.refresh(lost),
            Err(TokenToolError::RevocationMissing)
        ));
        assert!(matches!(
            file.refresh(lost + Duration::from_millis(500)),
            Err(TokenToolError::RevocationUnavailable)
        ));
        assert!(file.contains(&revoked), "a lost file revokes nothing back");

        // A new list with this entry alone would forget the earlier revocations.
        let revoke = || RevocationList::insert_durable(&path, [0x22; 32]);
        assert!(matches!(revoke(), Err(TokenToolError::RevocationMissing)));
        assert!(!path.exists());
        fs::write(&path, b"").expect("truncated list");
        assert!(matches!(revoke(), Err(TokenToolError::RevocationMissing)));

        fs::write(&path, b"[]\n").expect("the operator's decision");
        revoke().expect("revoke");
        file.refresh(lost + REVOCATION_RETRY_PAUSE)
            .expect("the next attempt reads the new file");
        assert_eq!(file.token_ids(), [[0x22; 32]]);
    }
    #[test]
    fn revocation_list_round_trip() {
        let dir = tempdir().expect("tmp");
        let path = dir.path().join("revocations.json");
        let mut list = RevocationList::default();
        list.insert([0x11; 32]).expect("insert first token");
        list.insert([0x22; 32]).expect("insert second token");
        #[cfg(unix)]
        list.write(&path).expect("write");
        #[cfg(windows)]
        {
            assert!(matches!(
                list.write(&path),
                Err(TokenToolError::Io(error)) if error.kind() == io::ErrorKind::Unsupported
            ));
            assert!(!path.exists());
            fs::write(&path, list.to_canonical_json_bytes().unwrap()).expect("write fixture");
        }
        let loaded = RevocationList::load(&path).expect("load");
        assert_eq!(
            loaded.entries().map(hex::encode).collect::<Vec<_>>(),
            vec![hex::encode([0x11; 32]), hex::encode([0x22; 32])]
        );
        assert_eq!(
            list.to_canonical_json_bytes().expect("render list"),
            format!(
                "[\n  \"{}\",\n  \"{}\"\n]\n",
                hex::encode([0x11; 32]),
                hex::encode([0x22; 32])
            )
            .into_bytes()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
            let metadata = fs::metadata(&path).expect("revocation-list metadata");
            assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
            assert_eq!(metadata.nlink(), 1);
        }
    }
    #[cfg(unix)]
    #[test]
    fn a_revocation_keeps_the_list_readable_for_the_relay_account() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let dir = tempdir().expect("tmp");
        let path = dir.path().join("revocations.json");
        fs::write(&path, b"[]\n").expect("empty list");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("group access");
        let before = fs::metadata(&path).expect("metadata");
        assert!(RevocationList::insert_durable(&path, [0x11; 32]).expect("revoke"));
        let after = fs::metadata(&path).expect("metadata");
        assert_ne!(before.ino(), after.ino());
        assert_eq!(after.mode() & 0o777, 0o640);
        assert_eq!(after.gid(), before.gid());
    }
    #[cfg(unix)]
    #[test]
    fn durable_revocation_insert_serializes_concurrent_writers() {
        use std::{
            os::unix::fs::{MetadataExt as _, PermissionsExt as _},
            sync::{Arc, Barrier},
            thread,
        };

        let dir = tempdir().expect("tmp");
        let path = Arc::new(
            fs::canonicalize(dir.path())
                .expect("canonical temporary directory")
                .join("revocations.json"),
        );
        fs::write(path.as_path(), b"[]\n").expect("empty list");
        let barrier = Arc::new(Barrier::new(3));
        let handles = [[0x11; 32], [0x22; 32]].map(|token_id| {
            let path = Arc::clone(&path);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                RevocationList::insert_durable(path.as_path(), token_id)
            })
        });
        barrier.wait();
        for handle in handles {
            assert!(
                handle
                    .join()
                    .expect("revocation writer must not panic")
                    .expect("durable revocation insert"),
                "each distinct identifier must be inserted"
            );
        }
        let loaded = RevocationList::load(path.as_path()).expect("load merged list");
        assert_eq!(
            loaded.entries().copied().collect::<Vec<_>>(),
            vec![[0x11; 32], [0x22; 32]]
        );
        let lock_path = revocation_lock_path(path.as_path()).expect("lock path");
        let metadata = fs::metadata(lock_path).expect("stable lock metadata");
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        assert_eq!(metadata.nlink(), 1);
    }
    #[cfg(unix)]
    #[test]
    fn opening_an_empty_lock_tolerates_only_a_change_time_tick() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempdir().unwrap();
        let destination = dir.path().join("revocations.json");
        let (path, lock) = RevocationFileLock::acquire(&destination).unwrap();
        let before = FileMetadata::of(&lock.file).unwrap();
        let permissions = before.permissions();
        // Model the final metadata update of a concurrent creator without a
        // scheduling dependency. No new writer receives access.
        lock.file
            .set_permissions(fs::Permissions::from_mode(0o400))
            .unwrap();
        assert!(!revocation_lock_metadata_matches(
            &before,
            &FileMetadata::of(&lock.file).unwrap()
        ));
        lock.file.set_permissions(permissions).unwrap();
        let opened = FileMetadata::symlink_metadata(&lock.path).unwrap();
        assert!(revocation_lock_metadata_matches(&before, &opened));
        lock.validate().unwrap();

        let replacement = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        assert!(!revocation_lock_metadata_matches(
            &before,
            &FileMetadata::of(replacement.as_file()).unwrap()
        ));
        let mut writer = &lock.file;
        writer.write_all(b"changed").unwrap();
        assert!(!revocation_lock_metadata_matches(
            &before,
            &FileMetadata::of(&lock.file).unwrap()
        ));
        assert!(!path.exists());
    }
    #[cfg(unix)]
    #[test]
    fn durable_revocation_insert_rejects_linked_lock_path() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let dir = tempdir().expect("tmp");
        let parent = fs::canonicalize(dir.path()).expect("canonical temporary directory");
        let path = parent.join("revocations.json");
        let lock_path = revocation_lock_path(&path).expect("lock path");
        let target = parent.join("lock-target");
        fs::write(&target, b"sentinel").expect("write lock target");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600))
            .expect("make target private");
        symlink(&target, &lock_path).expect("create lock symlink");
        let error = RevocationList::insert_durable(&path, [0x11; 32])
            .expect_err("symlinked lock must fail");
        assert!(matches!(error, TokenToolError::Io(_)));
        assert_eq!(fs::read(&target).expect("read target"), b"sentinel");
        assert!(!path.exists());

        fs::remove_file(&lock_path).expect("remove lock symlink");
        fs::hard_link(&target, &lock_path).expect("create lock hard link");
        let error = RevocationList::insert_durable(&path, [0x22; 32])
            .expect_err("multiply-linked lock must fail");
        assert!(matches!(error, TokenToolError::Io(_)));
        assert_eq!(fs::read(&target).expect("read target"), b"sentinel");
        assert!(!path.exists());
    }
    #[test]
    fn revocation_file_limit_accepts_exact_and_rejects_plus_one() {
        let dir = tempdir().expect("tmp");
        let exact = dir.path().join("exact.json");
        let mut bytes = b"[]".to_vec();
        bytes.resize(REVOCATION_LIST_MAX_FILE_BYTES_V1, b' ');
        std::fs::write(&exact, bytes).expect("write exact file");
        assert_eq!(
            RevocationList::load(&exact)
                .expect("exact file limit must load")
                .entries()
                .count(),
            0
        );
        let plus_one = dir.path().join("plus-one.json");
        let file = File::create(&plus_one).expect("create oversized file");
        file.set_len(
            u64::try_from(REVOCATION_LIST_MAX_FILE_BYTES_V1 + 1)
                .expect("fixed file limit fits u64"),
        )
        .expect("size oversized file");
        let error = RevocationList::load(&plus_one).expect_err("file limit + 1 must fail");
        assert!(
            matches!(error, TokenToolError::Io(ref source) if source.kind() == io::ErrorKind::InvalidData),
            "unexpected error: {error:?}"
        );
    }
    /// The flag has a different value on ARM Linux, so the open itself must refuse, without the
    /// checks around it.
    #[cfg(unix)]
    #[test]
    fn a_direct_open_of_a_revocation_list_refuses_a_symlink() {
        let dir = tempdir().expect("tempdir");
        let (target, link) = (dir.path().join("target"), dir.path().join("link"));
        std::fs::write(&target, b"{}").expect("target");
        std::os::unix::fs::symlink(&target, &link).expect("link");
        assert!(open_revocation_file_direct(&target).is_ok());
        assert!(open_revocation_file_direct(&link).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn revocation_list_rejects_symlink_input() {
        use std::os::unix::fs::symlink;
        let dir = tempdir().expect("tmp");
        let target = dir.path().join("target.json");
        let link = dir.path().join("link.json");
        std::fs::write(&target, b"[]").expect("write target");
        symlink(&target, &link).expect("create symlink");
        let error = RevocationList::load(&link).expect_err("symlink must fail");
        assert!(
            matches!(error, TokenToolError::Io(ref source) if source.kind() == io::ErrorKind::InvalidData),
            "unexpected error: {error:?}"
        );
    }
    #[cfg(unix)]
    #[test]
    fn revocation_list_write_rejects_symlink_and_hardlink_destinations() {
        use std::os::unix::fs::symlink;
        let dir = tempdir().expect("tmp");
        let target = dir.path().join("target.json");
        let link = dir.path().join("link.json");
        fs::write(&target, b"original").expect("write target");
        symlink(&target, &link).expect("create symlink");
        let mut list = RevocationList::default();
        list.insert([0x11; 32]).expect("insert token");
        let error = list
            .write(&link)
            .expect_err("symlink destination must fail");
        assert!(
            matches!(error, TokenToolError::Io(ref source) if source.kind() == io::ErrorKind::InvalidData),
            "unexpected error: {error:?}"
        );
        assert_eq!(fs::read(&target).expect("read target"), b"original");

        let hardlink = dir.path().join("hardlink.json");
        fs::hard_link(&target, &hardlink).expect("create hard link");
        let error = list
            .write(&hardlink)
            .expect_err("multiply-linked destination must fail");
        assert!(
            matches!(error, TokenToolError::Io(ref source) if source.kind() == io::ErrorKind::PermissionDenied),
            "unexpected error: {error:?}"
        );
        assert_eq!(fs::read(&target).expect("read target"), b"original");
    }
    #[cfg(unix)]
    #[test]
    fn revocation_list_write_rejects_untrusted_parent() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempdir().expect("tmp");
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o777))
            .expect("make parent writable by other users");
        let path = dir.path().join("revocations.json");
        let mut list = RevocationList::default();
        list.insert([0x22; 32]).expect("insert token");
        let error = list
            .write(&path)
            .expect_err("untrusted parent custody must fail");
        assert!(
            matches!(error, TokenToolError::Io(ref source) if source.kind() == io::ErrorKind::PermissionDenied),
            "unexpected error: {error:?}"
        );
        assert!(!path.exists());
    }
    #[test]
    fn revocation_list_rejects_path_replacement_race() {
        let dir = tempdir().expect("tmp");
        let configured = dir.path().join("revocations.json");
        let replacement = dir.path().join("replacement.json");
        std::fs::write(&configured, b"[]").expect("write configured file");
        std::fs::write(&replacement, b"[]").expect("write replacement file");
        *REVOCATION_FILE_READ_REPLACEMENT
            .lock()
            .expect("race hook lock") = Some((configured.clone(), replacement));
        let error = RevocationList::load(&configured).expect_err("path replacement must fail");
        assert!(
            matches!(error, TokenToolError::Io(ref source) if source.kind() == io::ErrorKind::InvalidData),
            "unexpected error: {error:?}"
        );
    }
    #[test]
    fn revocation_preflight_enforces_depth_count_and_string_limits() {
        let dir = tempdir().expect("tmp");
        let deep = dir.path().join("deep.json");
        std::fs::write(&deep, b"[[\"00\"]]").expect("write deep input");
        assert!(matches!(
            RevocationList::load(&deep),
            Err(TokenToolError::RevocationPreflight(_))
        ));
        let long_string = dir.path().join("long-string.json");
        std::fs::write(
            &long_string,
            format!("[\"{}\"]", "a".repeat(REVOCATION_TOKEN_ID_HEX_BYTES + 1)),
        )
        .expect("write long string input");
        assert!(matches!(
            RevocationList::load(&long_string),
            Err(TokenToolError::RevocationPreflight(_))
        ));
        let too_many = dir.path().join("too-many.json");
        let token = format!("\"{}\"", "00".repeat(REVOCATION_TOKEN_ID_BYTES));
        let body = format!(
            "[{}]",
            std::iter::repeat_n(token, REVOCATION_LIST_MAX_ENTRIES_V1 + 1)
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(body.len() < REVOCATION_LIST_MAX_FILE_BYTES_V1);
        std::fs::write(&too_many, body).expect("write excessive count input");
        assert!(matches!(
            RevocationList::load(&too_many),
            Err(TokenToolError::RevocationPreflight(_))
        ));
    }
    #[test]
    fn revocation_preflight_accepts_maximally_escaped_exact_string() {
        let dir = tempdir().expect("tmp");
        let path = dir.path().join("escaped.json");
        let encoded = "\\u0061".repeat(REVOCATION_TOKEN_ID_HEX_BYTES);
        assert_eq!(
            encoded.len() + 2,
            REVOCATION_LIST_MAX_ENCODED_STRING_BYTES_V1
        );
        std::fs::write(&path, format!("[\"{encoded}\"]")).expect("write escaped id");
        let loaded = RevocationList::load(&path).expect("escaped exact string loads");
        assert_eq!(
            loaded.entries().copied().collect::<Vec<_>>(),
            vec![[0xaa; 32]]
        );
    }
    #[test]
    fn revocation_duplicate_error_preserves_input_index_and_spelling() {
        let dir = tempdir().expect("tmp");
        let path = dir.path().join("duplicate.json");
        let duplicate = "aa".repeat(REVOCATION_TOKEN_ID_BYTES);
        std::fs::write(
            &path,
            format!(
                "[\"{duplicate}\",\"{}\",\"{duplicate}\"]",
                "bb".repeat(REVOCATION_TOKEN_ID_BYTES)
            ),
        )
        .expect("write duplicate list");
        let error = RevocationList::load(&path).expect_err("duplicate must fail");
        assert!(
            matches!(error, TokenToolError::DuplicateRevocation { index: 2, ref token_id_hex } if token_id_hex == &duplicate),
            "unexpected error: {error:?}"
        );
    }
    #[test]
    fn revocation_consumer_rejects_noncanonical_uppercase_hex() {
        let dir = tempdir().expect("tmp");
        let path = dir.path().join("uppercase.json");
        std::fs::write(
            &path,
            format!("[\"{}\"]", "AA".repeat(REVOCATION_TOKEN_ID_BYTES)),
        )
        .expect("write uppercase list");
        let error =
            RevocationList::load(&path).expect_err("uppercase token identifiers must be rejected");
        assert!(matches!(
            error,
            TokenToolError::Hex {
                error: FromHexError::InvalidHexCharacter { c: 'A', index: 0 },
                ..
            }
        ));
    }
    #[test]
    fn revocation_producer_accepts_exact_count_and_rejects_plus_one() {
        let mut list = RevocationList::default();
        for index in 0..REVOCATION_LIST_MAX_ENTRIES_V1 {
            assert!(
                list.insert(revocation_id(index))
                    .expect("bounded insertion")
            );
        }
        let bytes = list
            .to_canonical_json_bytes()
            .expect("render exact-count list");
        assert_eq!(bytes.len(), REVOCATION_LIST_MAX_CANONICAL_BYTES_V1);
        let dir = tempdir().expect("tmp");
        let path = dir.path().join("exact-count.json");
        std::fs::write(&path, bytes).expect("write exact-count list");
        assert_eq!(
            RevocationList::load(&path)
                .expect("exact-count list must load")
                .entries()
                .count(),
            REVOCATION_LIST_MAX_ENTRIES_V1
        );
        let error = list
            .insert(revocation_id(REVOCATION_LIST_MAX_ENTRIES_V1))
            .expect_err("entry count + 1 must fail");
        assert!(matches!(
            error,
            TokenToolError::RevocationCapacity {
                actual,
                maximum: REVOCATION_LIST_MAX_ENTRIES_V1,
            } if actual == REVOCATION_LIST_MAX_ENTRIES_V1 + 1
        ));
    }
    #[test]
    fn decode_token_string_accepts_hex() {
        let bytes = vec![0xAA, 0xBB, 0xCC];
        let hex = hex::encode(&bytes);
        let decoded = decode_token_string(&hex).expect("decode");
        assert_eq!(decoded, bytes);
    }
    #[test]
    fn decode_token_string_accepts_base64() {
        let bytes = vec![1u8, 2, 3, 4];
        let b64 = BASE64.encode(&bytes);
        let decoded = decode_token_string(&b64).expect("decode");
        assert_eq!(decoded, bytes);
    }
}
