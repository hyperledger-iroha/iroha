//! Authenticated source and runtime build-identity derivation.
//!
//! Certified builds bind an official base commit to the complete materialized
//! Git tree and the separately pinned workspace `Cargo.lock`. The source
//! fingerprint is derived from those three values rather than accepted as an
//! arbitrary label. Sumeragi then derives its runtime fingerprint from the
//! package version, official commit, and authenticated source fingerprint
//! under a separate domain.
//!
//! The runtime fingerprint is a semantic source/runtime identity, not a digest
//! of final executable bytes. Deployment admission must authenticate it
//! together with the exact binary digest and certified build provenance.

use std::{
    fs::{self, File, Metadata},
    io::{BufReader, Read},
    path::{Component, Path, PathBuf},
};

use sha1::Sha1;
use sha2::{Digest, Sha256};

/// Environment variable carrying the official base commit for a certified build.
pub const OFFICIAL_COMMIT_ENV: &str = "IROHA_GIT_COMMIT_HASH";
/// Environment variable carrying the complete materialized Git tree.
pub const SOURCE_TREE_ENV: &str = "IROHA_BUILD_SOURCE_TREE";
/// Environment variable carrying the SHA-256 of the separately admitted lock.
pub const CARGO_LOCK_SHA256_ENV: &str = "IROHA_BUILD_CARGO_LOCK_SHA256";
/// Environment variable carrying the derived authenticated source fingerprint.
pub const SOURCE_FINGERPRINT_ENV: &str = "IROHA_BUILD_SOURCE_FINGERPRINT";
/// Retired arbitrary build-label environment variable.
pub const RETIRED_BUILD_FINGERPRINT_ENV: &str = "IROHA_BUILD_FINGERPRINT";

const SOURCE_FINGERPRINT_DOMAIN: &[u8] = b"iroha:authenticated-source:v1";
const RUNTIME_BUILD_IDENTITY_DOMAIN: &[u8] = b"iroha:sumeragi-runtime-build:v1";
const DEVELOPER_BUILD_IDENTITY_DOMAIN: &[u8] = b"iroha:sumeragi-developer-build:v1";

/// Classified source-identity inputs observed by `build.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceIdentityInput<'a> {
    /// Ordinary developer build with no certification claim.
    Developer,
    /// Complete certified source identity requiring worktree verification.
    Certified {
        /// Official base commit.
        official_commit: &'a str,
        /// Complete materialized source tree.
        source_tree: &'a str,
        /// SHA-256 of the separately admitted workspace lock.
        cargo_lock_sha256: &'a str,
        /// SHA-256 source fingerprint derived from commit, tree, and lock.
        source_fingerprint: &'a str,
    },
}

/// Classify build-script source-identity inputs without accepting partial or
/// retired relabelling state.
///
/// # Errors
///
/// Returns an error when the retired arbitrary label is present or when only
/// part of the certified identity triplet is supplied.
pub fn classify_source_identity_input<'a>(
    official_commit: Option<&'a str>,
    source_tree: Option<&'a str>,
    cargo_lock_sha256: Option<&'a str>,
    source_fingerprint: Option<&'a str>,
    retired_fingerprint_present: bool,
) -> Result<SourceIdentityInput<'a>, String> {
    if retired_fingerprint_present {
        return Err(format!(
            "{} is retired because it permitted arbitrary build relabelling",
            RETIRED_BUILD_FINGERPRINT_ENV
        ));
    }
    match (
        official_commit,
        source_tree,
        cargo_lock_sha256,
        source_fingerprint,
    ) {
        (None, None, None, None) => Ok(SourceIdentityInput::Developer),
        (
            Some(official_commit),
            Some(source_tree),
            Some(cargo_lock_sha256),
            Some(source_fingerprint),
        ) => Ok(SourceIdentityInput::Certified {
            official_commit,
            source_tree,
            cargo_lock_sha256,
            source_fingerprint,
        }),
        _ => Err(format!(
            "certified Iroha builds require {}, {}, {}, and {} together",
            OFFICIAL_COMMIT_ENV, SOURCE_TREE_ENV, CARGO_LOCK_SHA256_ENV, SOURCE_FINGERPRINT_ENV
        )),
    }
}

/// Derive the canonical SHA-256 source fingerprint for a certified source tree.
///
/// # Errors
///
/// Returns an error when either Git identity is not canonical lowercase SHA-1
/// hexadecimal.
pub fn authenticated_source_fingerprint(
    official_commit: &str,
    source_tree: &str,
    cargo_lock_sha256: &str,
) -> Result<String, String> {
    let preimage = authenticated_source_preimage(official_commit, source_tree, cargo_lock_sha256)?;
    Ok(lower_hex(&Sha256::digest(preimage)))
}

/// Construct the domain-separated authenticated source preimage.
///
/// This byte-level function is public so release tooling in other languages
/// can reproduce and test the exact certified identity.
///
/// # Errors
///
/// Returns an error when either Git identity is not canonical lowercase SHA-1
/// hexadecimal.
pub fn authenticated_source_preimage(
    official_commit: &str,
    source_tree: &str,
    cargo_lock_sha256: &str,
) -> Result<Vec<u8>, String> {
    require_lower_hex(official_commit, 40, "official Git commit")?;
    require_lower_hex(source_tree, 40, "materialized source tree")?;
    require_lower_hex(cargo_lock_sha256, 64, "Cargo.lock SHA-256")?;
    encode_identity(
        SOURCE_FINGERPRINT_DOMAIN,
        &[
            ("official_git_commit", official_commit),
            ("source_tree", source_tree),
            ("cargo_lock_sha256", cargo_lock_sha256),
        ],
    )
}

/// Construct the domain-separated Sumeragi runtime build preimage.
///
/// Callers hash this preimage with [`iroha_crypto::Hash::new`] so the value
/// stored in `SumeragiV2Status::build_fingerprint` retains Iroha's canonical
/// hash representation. The result identifies authenticated source semantics;
/// it is not a substitute for an exact binary hash in release provenance.
///
/// # Errors
///
/// Returns an error when a source identity or package version is noncanonical.
pub fn authenticated_runtime_build_preimage(
    package_version: &str,
    official_commit: &str,
    source_fingerprint: &str,
) -> Result<Vec<u8>, String> {
    require_field(package_version, "package version")?;
    require_lower_hex(official_commit, 40, "official Git commit")?;
    require_lower_hex(source_fingerprint, 64, "source fingerprint")?;
    encode_identity(
        RUNTIME_BUILD_IDENTITY_DOMAIN,
        &[
            ("package_version", package_version),
            ("official_git_commit", official_commit),
            ("source_fingerprint_sha256", source_fingerprint),
        ],
    )
}

/// Construct a clearly non-certified developer-build preimage.
///
/// Developer builds intentionally use a separate domain and cannot collide
/// with a certified runtime identity.
pub fn developer_runtime_build_preimage(package_version: &str, git_commit: &str) -> Vec<u8> {
    encode_identity(
        DEVELOPER_BUILD_IDENTITY_DOMAIN,
        &[
            ("package_version", package_version),
            ("git_commit", git_commit),
        ],
    )
    .expect("static developer build-identity fields are bounded")
}

/// Return the runtime build preimage embedded in this `iroha_core` build.
///
/// # Errors
///
/// Returns an error if build-script outputs are partial or internally
/// inconsistent. Certified builds are expected to make this function
/// infallible by validating all four source-identity values in `build.rs`.
pub fn compiled_runtime_build_preimage(package_version: &str) -> Result<Vec<u8>, String> {
    let commit = option_env!("GIT_COMMIT_HASH").unwrap_or("unknown");
    match (
        option_env!("IROHA_BUILD_SOURCE_TREE"),
        option_env!("IROHA_BUILD_CARGO_LOCK_SHA256"),
        option_env!("IROHA_BUILD_SOURCE_FINGERPRINT"),
    ) {
        (Some(source_tree), Some(cargo_lock_sha256), Some(source_fingerprint)) => {
            let derived = authenticated_source_fingerprint(commit, source_tree, cargo_lock_sha256)?;
            if derived != source_fingerprint {
                return Err(
                    "compiled source fingerprint does not match the compiled commit/tree/lock"
                        .to_owned(),
                );
            }
            authenticated_runtime_build_preimage(package_version, commit, source_fingerprint)
        }
        (None, None, None) => Ok(developer_runtime_build_preimage(package_version, commit)),
        _ => Err("compiled source identity is incomplete".to_owned()),
    }
}

/// Verify that a frozen source directory exactly materializes the admitted Git
/// tree, excluding only the separately authenticated root `Cargo.lock`.
///
/// This deliberately does not require `.git`: certified release builders use
/// `git archive`, apply the authenticated patch queue, add the pinned ignored
/// lock, and compile that plain directory. Every other entry is hashed with
/// Git blob/tree framing, canonical modes, and canonical Git sort order.
///
/// # Errors
///
/// Returns an error if the complete materialized tree differs from the
/// admitted identity, contains Git metadata, escaping links, or special files,
/// or changes while it is hashed.
pub fn verify_materialized_source_tree(
    source_root: &Path,
    expected_tree: &str,
) -> Result<(), String> {
    require_lower_hex(expected_tree, 40, "materialized source tree")?;
    let source_root = canonical_regular_source_root(source_root)?;
    let actual_tree = lower_hex(&hash_git_tree(&source_root, &source_root)?);
    if actual_tree != expected_tree {
        return Err(format!(
            "materialized source tree {actual_tree} does not match admitted tree {expected_tree}"
        ));
    }
    Ok(())
}

/// Verify the exact separately admitted root `Cargo.lock`.
///
/// # Errors
///
/// Returns an error for a noncanonical digest, missing/empty/nonregular lock,
/// symlink, content drift, or a file that changes while being hashed.
pub fn verify_materialized_cargo_lock(
    source_root: &Path,
    expected_sha256: &str,
) -> Result<(), String> {
    require_lower_hex(expected_sha256, 64, "Cargo.lock SHA-256")?;
    let source_root = canonical_regular_source_root(source_root)?;
    let lock = source_root.join("Cargo.lock");
    let metadata = fs::symlink_metadata(&lock)
        .map_err(|error| format!("failed to inspect materialized Cargo.lock: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() == 0 {
        return Err("materialized Cargo.lock must be one non-empty regular nonsymlink file".into());
    }
    let actual = lower_hex(&hash_regular_file_sha256(&lock, &metadata)?);
    if actual != expected_sha256 {
        return Err(format!(
            "materialized Cargo.lock SHA-256 {actual} does not match admitted digest {expected_sha256}"
        ));
    }
    Ok(())
}

fn hash_git_tree(root: &Path, directory: &Path) -> Result<[u8; 20], String> {
    let before = fs::symlink_metadata(directory)
        .map_err(|error| format!("failed to inspect source directory: {error}"))?;
    if !before.is_dir() || before.file_type().is_symlink() {
        return Err("materialized source contains an unsafe directory".to_owned());
    }
    let mut records = Vec::new();
    let children = fs::read_dir(directory)
        .map_err(|error| format!("failed to enumerate materialized source: {error}"))?;
    for child in children {
        let child =
            child.map_err(|error| format!("failed to enumerate materialized source: {error}"))?;
        let path = child.path();
        let name = os_bytes(&child.file_name())?;
        if name == b".git" {
            return Err("materialized source unexpectedly contains .git".to_owned());
        }
        if directory == root && name == b"Cargo.lock" {
            continue;
        }
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("failed to inspect materialized source entry: {error}"))?;
        let (mode, digest, sort_key) = if metadata.is_dir() {
            let digest = hash_git_tree(root, &path)?;
            let mut sort_key = name.clone();
            sort_key.push(b'/');
            (b"40000".as_slice(), digest, sort_key)
        } else if metadata.is_file() {
            let digest = hash_regular_file_sha1(&path, &metadata)?;
            let mode = if is_executable(&metadata) {
                b"100755".as_slice()
            } else {
                b"100644".as_slice()
            };
            (mode, digest, name.clone())
        } else if metadata.file_type().is_symlink() {
            let target_before = fs::read_link(&path)
                .map_err(|error| format!("failed to read materialized source symlink: {error}"))?;
            ensure_symlink_target_is_contained(root, &path, &target_before)?;
            let target_bytes = path_bytes(&target_before)?;
            let digest = hash_git_object::<20, Sha1>(b"blob", &target_bytes);
            let target_after = fs::read_link(&path).map_err(|error| {
                format!("failed to re-read materialized source symlink: {error}")
            })?;
            let after = fs::symlink_metadata(&path).map_err(|error| {
                format!("failed to re-inspect materialized source symlink: {error}")
            })?;
            if target_before != target_after || !same_metadata(&metadata, &after) {
                return Err("materialized source symlink changed while it was hashed".to_owned());
            }
            (b"120000".as_slice(), digest, name.clone())
        } else {
            return Err("materialized source contains a special file".to_owned());
        };
        let mut record = Vec::with_capacity(mode.len() + name.len() + 22);
        record.extend_from_slice(mode);
        record.push(b' ');
        record.extend_from_slice(&name);
        record.push(0);
        record.extend_from_slice(&digest);
        records.push((sort_key, record));
    }
    records.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    let mut body = Vec::new();
    for (_, record) in records {
        body.extend_from_slice(&record);
    }
    let after = fs::symlink_metadata(directory)
        .map_err(|error| format!("failed to re-inspect source directory: {error}"))?;
    if !same_metadata(&before, &after) {
        return Err("materialized source directory changed while it was hashed".to_owned());
    }
    Ok(hash_git_object::<20, Sha1>(b"tree", &body))
}

fn canonical_regular_source_root(source_root: &Path) -> Result<PathBuf, String> {
    let original_metadata = fs::symlink_metadata(source_root)
        .map_err(|error| format!("failed to inspect materialized source root: {error}"))?;
    if original_metadata.file_type().is_symlink() || !original_metadata.is_dir() {
        return Err("materialized source root must be one regular nonsymlink directory".to_owned());
    }
    source_root
        .canonicalize()
        .map_err(|error| format!("failed to canonicalize materialized source: {error}"))
}

fn ensure_symlink_target_is_contained(
    root: &Path,
    link: &Path,
    target: &Path,
) -> Result<(), String> {
    let candidate = if target.is_absolute() {
        target.to_path_buf()
    } else {
        link.parent()
            .ok_or_else(|| "materialized source symlink has no parent".to_owned())?
            .join(target)
    };
    let normalized = lexically_normalize_absolute(&candidate)?;
    if !normalized.starts_with(root) {
        return Err("materialized source symlink escapes the authenticated tree".to_owned());
    }

    // `git archive` can legitimately contain a dangling in-tree symlink. Walk
    // upward until an existing ancestor can be canonicalized; this accepts a
    // missing in-tree target while still detecting an existing intermediate
    // symlink that redirects the target outside the authenticated root.
    let mut probe = normalized.as_path();
    loop {
        match probe.canonicalize() {
            Ok(resolved) => {
                if !resolved.starts_with(root) {
                    return Err(
                        "materialized source symlink escapes the authenticated tree".to_owned()
                    );
                }
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                probe = probe.parent().ok_or_else(|| {
                    "materialized source symlink target has no existing ancestor".to_owned()
                })?;
            }
            Err(error) => {
                return Err(format!(
                    "failed to authenticate materialized source symlink target: {error}"
                ));
            }
        }
    }
}

fn lexically_normalize_absolute(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(
            "materialized source symlink target is not absolute after resolution".to_owned(),
        );
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err(
                        "materialized source symlink escapes the filesystem root".to_owned()
                    );
                }
            }
            Component::Normal(value) => normalized.push(value),
        }
    }
    Ok(normalized)
}

fn hash_regular_file_sha1(path: &Path, metadata: &Metadata) -> Result<[u8; 20], String> {
    hash_regular_file::<20, Sha1>(path, metadata, Some(b"blob"))
}

fn hash_regular_file_sha256(path: &Path, metadata: &Metadata) -> Result<[u8; 32], String> {
    hash_regular_file::<32, Sha256>(path, metadata, None)
}

fn hash_regular_file<const N: usize, H>(
    path: &Path,
    before: &Metadata,
    git_kind: Option<&[u8]>,
) -> Result<[u8; N], String>
where
    H: Digest + Default,
{
    let file = File::open(path).map_err(|error| format!("failed to open source file: {error}"))?;
    let opened = file
        .metadata()
        .map_err(|error| format!("failed to inspect open source file: {error}"))?;
    if !opened.is_file() || !same_metadata(before, &opened) {
        return Err("materialized source file changed before it was hashed".to_owned());
    }
    let mut hasher = H::new();
    if let Some(kind) = git_kind {
        hasher.update(kind);
        hasher.update(b" ");
        hasher.update(before.len().to_string().as_bytes());
        hasher.update([0]);
    }
    let mut reader = BufReader::new(file);
    let mut buffer = [0_u8; 64 * 1024];
    let mut count = 0_u64;
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| format!("failed to read source file: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        count = count
            .checked_add(u64::try_from(read).map_err(|_| "source file is too large".to_owned())?)
            .ok_or_else(|| "source file is too large".to_owned())?;
    }
    let opened_after = reader
        .get_ref()
        .metadata()
        .map_err(|error| format!("failed to re-inspect open source file: {error}"))?;
    let path_after = fs::symlink_metadata(path)
        .map_err(|error| format!("failed to re-inspect source file path: {error}"))?;
    if count != before.len()
        || !same_metadata(before, &opened_after)
        || !same_metadata(before, &path_after)
    {
        return Err("materialized source file changed while it was hashed".to_owned());
    }
    hasher
        .finalize()
        .as_slice()
        .try_into()
        .map_err(|_| "cryptographic digest has the wrong length".to_owned())
}

fn hash_git_object<const N: usize, H>(kind: &[u8], body: &[u8]) -> [u8; N]
where
    H: Digest + Default,
{
    let mut hasher = H::new();
    hasher.update(kind);
    hasher.update(b" ");
    hasher.update(body.len().to_string().as_bytes());
    hasher.update([0]);
    hasher.update(body);
    hasher
        .finalize()
        .as_slice()
        .try_into()
        .expect("digest output length is statically known")
}

#[cfg(unix)]
fn same_metadata(left: &Metadata, right: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.mode() == right.mode()
        && left.nlink() == right.nlink()
        && left.uid() == right.uid()
        && left.gid() == right.gid()
        && left.size() == right.size()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

#[cfg(not(unix))]
fn same_metadata(left: &Metadata, right: &Metadata) -> bool {
    left.file_type() == right.file_type()
        && left.len() == right.len()
        && left.permissions().readonly() == right.permissions().readonly()
        && left.modified().ok() == right.modified().ok()
}

#[cfg(unix)]
fn is_executable(metadata: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &Metadata) -> bool {
    false
}

#[cfg(unix)]
fn os_bytes(value: &std::ffi::OsStr) -> Result<Vec<u8>, String> {
    use std::os::unix::ffi::OsStrExt;
    Ok(value.as_bytes().to_vec())
}

#[cfg(not(unix))]
fn os_bytes(value: &std::ffi::OsStr) -> Result<Vec<u8>, String> {
    value
        .to_str()
        .map(|value| value.as_bytes().to_vec())
        .ok_or_else(|| "materialized source filename is not UTF-8".to_owned())
}

fn path_bytes(value: &Path) -> Result<Vec<u8>, String> {
    os_bytes(value.as_os_str())
}

fn encode_identity(domain: &[u8], fields: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    let mut encoded = Vec::new();
    push_bytes(&mut encoded, domain, "identity domain")?;
    let field_count =
        u16::try_from(fields.len()).map_err(|_| "identity field count exceeds u16".to_owned())?;
    encoded.extend_from_slice(&field_count.to_be_bytes());
    for (label, value) in fields {
        require_field(label, "identity field label")?;
        require_field(value, label)?;
        push_bytes(&mut encoded, label.as_bytes(), "identity field label")?;
        push_bytes(&mut encoded, value.as_bytes(), label)?;
    }
    Ok(encoded)
}

fn push_bytes(target: &mut Vec<u8>, value: &[u8], label: &str) -> Result<(), String> {
    let len = u32::try_from(value.len()).map_err(|_| format!("{label} exceeds u32 length"))?;
    target.extend_from_slice(&len.to_be_bytes());
    target.extend_from_slice(value);
    Ok(())
}

fn require_field(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty() || !value.is_ascii() || value.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(format!(
            "{label} is not one non-empty canonical ASCII value"
        ));
    }
    Ok(())
}

fn require_lower_hex(value: &str, len: usize, label: &str) -> Result<(), String> {
    if value.len() != len
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(format!(
            "{label} must be exactly {len} lowercase hexadecimal characters"
        ));
    }
    Ok(())
}

fn lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    const COMMIT: &str = "fd251e78e4a9b337de0b50dcbf4c345b658271a0";
    const TREE: &str = "e81816ad04448450caa4a96dcaa4693b323ac749";
    const LOCK: &str = "90b5c32be82b2322b5a9152ea3bbd5cb4cfb6c0ba9b5c1d396a2cfc49923d6a9";

    #[test]
    fn source_and_runtime_identities_are_domain_separated_and_field_bound() {
        let source = authenticated_source_fingerprint(COMMIT, TREE, LOCK)
            .expect("derive source fingerprint");
        assert_eq!(source.len(), 64);
        assert_ne!(
            source,
            authenticated_source_fingerprint(COMMIT, &format!("0{}", &TREE[1..]), LOCK)
                .expect("derive different source fingerprint")
        );
        assert_ne!(
            source,
            authenticated_source_fingerprint(COMMIT, TREE, &format!("0{}", &LOCK[1..]))
                .expect("derive lock-distinct source fingerprint")
        );

        let runtime = authenticated_runtime_build_preimage("2.0.0", COMMIT, &source)
            .expect("derive runtime build preimage");
        assert_ne!(runtime, developer_runtime_build_preimage("2.0.0", COMMIT));
        assert_ne!(
            runtime,
            authenticated_runtime_build_preimage("2.0.1", COMMIT, &source)
                .expect("derive version-distinct runtime preimage")
        );
    }

    #[test]
    fn source_identity_rejects_noncanonical_or_arbitrary_labels() {
        assert!(authenticated_source_fingerprint(&COMMIT.to_uppercase(), TREE, LOCK).is_err());
        assert!(authenticated_source_fingerprint(COMMIT, "0", LOCK).is_err());
        assert!(authenticated_source_fingerprint(COMMIT, TREE, &LOCK.to_uppercase()).is_err());
        assert!(authenticated_runtime_build_preimage("2.0.0", COMMIT, &"f".repeat(63)).is_err());
    }

    #[test]
    fn certified_input_classification_rejects_partial_and_retired_state() {
        assert_eq!(
            classify_source_identity_input(None, None, None, None, false)
                .expect("developer build identity"),
            SourceIdentityInput::Developer
        );
        assert!(classify_source_identity_input(Some(COMMIT), None, None, None, false).is_err());
        assert!(classify_source_identity_input(None, Some(TREE), None, None, false).is_err());
        assert!(
            classify_source_identity_input(
                Some(COMMIT),
                Some(TREE),
                None,
                Some(&"f".repeat(64)),
                false,
            )
            .is_err()
        );
        assert!(
            classify_source_identity_input(
                Some(COMMIT),
                Some(TREE),
                Some(LOCK),
                Some(&"f".repeat(64)),
                true,
            )
            .expect_err("retired label fails closed")
            .contains("retired")
        );
    }

    #[test]
    fn plain_tree_verifier_matches_git_and_includes_ignore_matching_files() {
        let materialized = tempfile::tempdir().expect("temporary materialized source");
        let detached_git = tempfile::tempdir().expect("temporary detached Git storage");
        fs::write(materialized.path().join(".gitignore"), b"ignored.build\n")
            .expect("write authenticated ignore rule");
        fs::write(materialized.path().join("tracked.rs"), b"patched\n")
            .expect("write tracked source");
        fs::write(
            materialized.path().join("ignored.build"),
            b"authenticated despite ignore rule\n",
        )
        .expect("write ignore-matching tracked source");
        #[cfg(unix)]
        {
            fs::create_dir(materialized.path().join("links")).expect("create symlink directory");
            std::os::unix::fs::symlink(
                "../missing/artifact",
                materialized.path().join("links/missing-artifact"),
            )
            .expect("create dangling in-tree symlink");
        }
        run_git(materialized.path(), ["init", "-q"]);
        run_git(materialized.path(), ["add", "-f", "--all"]);
        let expected_tree = run_git_text(materialized.path(), ["write-tree"]);
        fs::rename(
            materialized.path().join(".git"),
            detached_git.path().join("source.git"),
        )
        .expect("detach Git metadata from materialization");
        assert!(!materialized.path().join(".git").exists());

        let lock_bytes = b"# exact dependency graph\n";
        fs::write(materialized.path().join("Cargo.lock"), lock_bytes)
            .expect("write separately admitted lock");
        let lock_sha256 = lower_hex(&Sha256::digest(lock_bytes));

        verify_materialized_source_tree(materialized.path(), &expected_tree)
            .expect("verify exact no-.git materialized tree");
        verify_materialized_cargo_lock(materialized.path(), &lock_sha256)
            .expect("verify separately admitted lock");

        #[cfg(unix)]
        {
            let link_parent = tempfile::tempdir().expect("temporary source-root link parent");
            let root_link = link_parent.path().join("source-link");
            std::os::unix::fs::symlink(materialized.path(), &root_link)
                .expect("create source-root symlink");
            assert!(
                verify_materialized_source_tree(&root_link, &expected_tree)
                    .expect_err("reject source-root symlink")
                    .contains("nonsymlink directory")
            );
            assert!(
                verify_materialized_cargo_lock(&root_link, &lock_sha256)
                    .expect_err("reject source-root symlink for lock verification")
                    .contains("nonsymlink directory")
            );

            let escaping = materialized.path().join("escaping-link");
            std::os::unix::fs::symlink("/outside-the-authenticated-source/missing", &escaping)
                .expect("create escaping source symlink");
            assert!(
                verify_materialized_source_tree(materialized.path(), &expected_tree)
                    .expect_err("reject escaping source symlink")
                    .contains("escapes the authenticated tree")
            );
            fs::remove_file(escaping).expect("remove exact temporary escaping symlink");
        }

        fs::write(
            materialized.path().join(".git"),
            b"forbidden metadata pointer\n",
        )
        .expect("write forbidden Git metadata");
        assert!(
            verify_materialized_source_tree(materialized.path(), &expected_tree)
                .expect_err("reject embedded Git metadata")
                .contains("contains .git")
        );
        fs::remove_file(materialized.path().join(".git"))
            .expect("remove exact temporary Git metadata");

        let wrong_tree = format!("0{}", &expected_tree[1..]);
        assert!(
            verify_materialized_source_tree(materialized.path(), &wrong_tree)
                .expect_err("reject a relabelled materialized tree")
                .contains("does not match admitted tree")
        );

        fs::write(
            materialized.path().join("ignored.build"),
            b"drift hidden by ignore rule\n",
        )
        .expect("drift ignore-matching tracked source");
        assert!(
            verify_materialized_source_tree(materialized.path(), &expected_tree)
                .expect_err("reject drift in ignore-matching source")
                .contains("does not match admitted tree")
        );

        fs::write(
            materialized.path().join("Cargo.lock"),
            b"different dependency graph\n",
        )
        .expect("drift dependency lock");
        assert!(
            verify_materialized_cargo_lock(materialized.path(), &lock_sha256)
                .expect_err("reject dependency lock drift")
                .contains("does not match admitted digest")
        );
    }

    fn run_git<const N: usize>(root: &Path, args: [&str; N]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .status()
            .expect("run git");
        assert!(status.success(), "git command failed");
    }

    fn run_git_text<const N: usize>(root: &Path, args: [&str; N]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .expect("run git");
        assert!(output.status.success(), "git command failed");
        String::from_utf8(output.stdout)
            .expect("git output UTF-8")
            .trim()
            .to_owned()
    }
}
