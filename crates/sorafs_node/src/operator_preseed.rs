//! Durable operator-preseed qualification validation for disabled-provider Inrou stores.

pub mod ingest;
#[cfg(unix)]
pub mod live;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read as _,
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt as _;

#[cfg(unix)]
unsafe extern "C" {
    fn geteuid() -> std::os::raw::c_uint;
}

use sorafs_manifest::operator_preseed::{
    OPERATOR_PRESEED_SESSION_MAX_STORES_V1, OPERATOR_PRESEED_SESSION_RECEIPT_VERSION_V1,
    OPERATOR_PRESEED_STORE_RECEIPT_DIR_V1, OperatorPreseedSessionReceiptV1,
};

use crate::governance_rooted_fs::{NativeMetadata, named_metadata, native_metadata};
use crate::store::StorageBackend;
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};

/// Maximum canonical bytes accepted for one durable V1 preseed qualification.
pub const OPERATOR_PRESEED_STORE_RECEIPT_MAX_BYTES_V1: u64 = 1024 * 1024;
/// Maximum retained content-addressed qualifications accepted at one store in V1.
pub const OPERATOR_PRESEED_STORE_RECEIPT_MAX_COUNT_V1: usize = 4096;

/// Return the fixed qualification directory below one canonical SoraFS store root.
#[must_use]
pub fn operator_preseed_store_receipt_dir(store_root: &Path) -> PathBuf {
    store_root.join(OPERATOR_PRESEED_STORE_RECEIPT_DIR_V1)
}

/// Compute the lowercase BLAKE3-256 identity of canonical receipt bytes.
#[must_use]
pub fn operator_preseed_receipt_digest_hex(receipt_bytes: &[u8]) -> String {
    hex::encode(blake3::hash(receipt_bytes).as_bytes())
}

/// Return the content-addressed path for canonical receipt bytes below one store.
#[must_use]
pub fn operator_preseed_store_receipt_path(store_root: &Path, receipt_bytes: &[u8]) -> PathBuf {
    operator_preseed_store_receipt_dir(store_root).join(format!(
        "{}.json",
        operator_preseed_receipt_digest_hex(receipt_bytes)
    ))
}

/// Install one canonical store-qualification staging file without replacing a final receipt.
///
/// # Errors
///
/// Rejects paths outside the fixed qualification directory, malformed staging/final names, or
/// any platform/filesystem failure that cannot provide an atomic create-only rename.
pub fn install_operator_preseed_store_receipt_staging(
    staging: &Path,
    destination: &Path,
) -> Result<(), String> {
    let staging_parent = staging
        .parent()
        .ok_or_else(|| "operator-preseed staging path has no parent".to_owned())?;
    if destination.parent() != Some(staging_parent)
        || staging_parent.file_name().and_then(|name| name.to_str())
            != Some(OPERATOR_PRESEED_STORE_RECEIPT_DIR_V1)
    {
        return Err(
            "operator-preseed staging and destination must share the fixed qualification directory"
                .to_owned(),
        );
    }
    let staging_name = staging
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "operator-preseed staging name must be UTF-8".to_owned())?;
    if !staging_name.starts_with(".qualification.") || !staging_name.ends_with(".tmp") {
        return Err("operator-preseed staging name is not canonical".to_owned());
    }
    let destination_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "operator-preseed destination name must be UTF-8".to_owned())?;
    let Some(digest_hex) = destination_name.strip_suffix(".json") else {
        return Err("operator-preseed destination name is not canonical".to_owned());
    };
    let digest = hex::decode(digest_hex)
        .map_err(|_| "operator-preseed destination digest must be lowercase hex".to_owned())?;
    if digest.len() != 32 || hex::encode(digest) != digest_hex {
        return Err(
            "operator-preseed destination digest must be exactly 32 lowercase hex bytes".to_owned(),
        );
    }
    install_qualification_no_replace(staging, destination).map_err(|error| {
        format!(
            "failed to atomically install operator-preseed qualification without replacement: {error}"
        )
    })
}

#[cfg(not(windows))]
fn install_qualification_no_replace(staging: &Path, destination: &Path) -> std::io::Result<()> {
    crate::governance_rooted_fs::rename_path_exclusive(staging, destination)
}

#[cfg(windows)]
fn install_qualification_no_replace(staging: &Path, destination: &Path) -> std::io::Result<()> {
    let parent = staging.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    if destination.parent() != Some(parent) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let private = iroha_fs::PrivateDirectory::open(parent)?;
    let owner = iroha_fs::OwnerDirectory::open(parent)?;
    let source = open_operator_preseed_file_nofollow(staging)?;
    let original = iroha_fs::FileSnapshot::of(&source, true)?;
    let movable = owner.open_movable_regular(
        staging
            .file_name()
            .ok_or(std::io::ErrorKind::InvalidInput)?,
    )?;
    if movable.snapshot()? != original {
        return Err(std::io::Error::other(
            "operator-preseed staging custody changed before publication",
        ));
    }
    let moved = movable.move_no_replace(
        &owner,
        destination
            .file_name()
            .ok_or(std::io::ErrorKind::InvalidInput)?,
    )?;
    moved.require_source_absent()?;
    private.revalidate()
}

fn decode_canonical_operator_preseed_receipt(
    bytes: &[u8],
) -> Result<OperatorPreseedSessionReceiptV1, String> {
    let receipt: OperatorPreseedSessionReceiptV1 = norito::json::from_slice(bytes)
        .map_err(|error| format!("failed to decode operator-preseed qualification: {error}"))?;
    receipt
        .validate()
        .map_err(|error| format!("invalid operator-preseed qualification: {error}"))?;
    let canonical = norito::json::to_vec(&receipt)
        .map_err(|error| format!("failed to re-encode operator-preseed qualification: {error}"))?;
    if canonical != bytes {
        return Err("operator-preseed qualification is not canonical compact JSON".to_owned());
    }
    Ok(receipt)
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn open_operator_preseed_file_nofollow(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    crate::fs_flags::set_no_follow_flag(&mut options);
    options.open(path)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn open_operator_preseed_file_nofollow(path: &Path) -> std::io::Result<fs::File> {
    let _ = path;
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "operator-preseed custody is unsupported",
    ))
}

/// Read and validate one canonical durable qualification file.
///
/// # Errors
///
/// Rejects non-regular, symlinked, oversized, non-canonical, or invalid receipts.
pub fn read_operator_preseed_store_receipt(
    path: &Path,
) -> Result<(OperatorPreseedSessionReceiptV1, Vec<u8>), String> {
    #[cfg(windows)]
    let _receipt_custody = iroha_fs::RetainedFile::open_private(path)
        .and_then(|file| {
            file.require_current_owner()?;
            Ok(file)
        })
        .map_err(|error| format!("operator-preseed private receipt custody: {error}"))?;
    let before = named_metadata(path).map_err(|error| {
        format!(
            "failed to inspect operator-preseed qualification {}: {error}",
            path.display()
        )
    })?;
    if before.file_type().is_symlink() || !before.is_file() {
        return Err(format!(
            "operator-preseed qualification {} must be one direct regular file",
            path.display()
        ));
    }
    validate_private_receipt_file_custody(path, &before)?;
    if before.len() == 0 || before.len() > OPERATOR_PRESEED_STORE_RECEIPT_MAX_BYTES_V1 {
        return Err(format!(
            "operator-preseed qualification {} has invalid length {}",
            path.display(),
            before.len()
        ));
    }
    let mut file = open_operator_preseed_file_nofollow(path).map_err(|error| {
        format!(
            "failed to open operator-preseed qualification {} without following links: {error}",
            path.display()
        )
    })?;
    let opened = native_metadata(&file).map_err(|error| {
        format!(
            "failed to inspect opened operator-preseed qualification {}: {error}",
            path.display()
        )
    })?;
    if !same_file_snapshot(&before, &opened) {
        return Err(format!(
            "operator-preseed qualification {} changed while it was opened",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(OPERATOR_PRESEED_STORE_RECEIPT_MAX_BYTES_V1 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            format!(
                "failed to read operator-preseed qualification {}: {error}",
                path.display()
            )
        })?;
    if bytes.is_empty()
        || u64::try_from(bytes.len()).unwrap_or(u64::MAX)
            > OPERATOR_PRESEED_STORE_RECEIPT_MAX_BYTES_V1
    {
        return Err(format!(
            "operator-preseed qualification {} exceeds its V1 byte limit",
            path.display()
        ));
    }
    let after = named_metadata(path).map_err(|error| {
        format!(
            "failed to re-inspect operator-preseed qualification {}: {error}",
            path.display()
        )
    })?;
    let after_open = native_metadata(&file).map_err(|error| {
        format!(
            "failed to re-inspect opened operator-preseed qualification {}: {error}",
            path.display()
        )
    })?;
    if !same_file_snapshot(&before, &after)
        || !same_file_snapshot(&opened, &after_open)
        || after.len() != u64::try_from(bytes.len()).unwrap_or(u64::MAX)
    {
        return Err(format!(
            "operator-preseed qualification {} changed while it was read",
            path.display()
        ));
    }
    let receipt = decode_canonical_operator_preseed_receipt(&bytes)?;
    let expected_name = format!("{}.json", operator_preseed_receipt_digest_hex(&bytes));
    if path.file_name().and_then(|name| name.to_str()) != Some(expected_name.as_str()) {
        return Err(format!(
            "operator-preseed qualification {} is not named by its exact BLAKE3 digest",
            path.display()
        ));
    }
    #[cfg(windows)]
    _receipt_custody
        .revalidate()
        .map_err(|error| format!("operator-preseed receipt changed during validation: {error}"))?;
    Ok((receipt, bytes))
}

/// Reconcile a helper crash that left an owner-private qualification staging file.
///
/// A canonical staging file is exclusively renamed to its exact content-addressed final path, or
/// removed when that exact final qualification is already durable.
///
/// # Errors
///
/// Rejects ambiguous staging custody, link counts, bytes, or final-file identity.
pub fn recover_operator_preseed_store_receipt_staging(store_root: &Path) -> Result<(), String> {
    recover_operator_preseed_store_receipt_staging_with_hook(store_root, |_| Ok(()))
}

fn recover_operator_preseed_store_receipt_staging_with_hook(
    store_root: &Path,
    mut after_stage_read: impl FnMut(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let directory = operator_preseed_store_receipt_dir(store_root);
    let metadata = match named_metadata(&directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "failed to inspect operator-preseed qualification directory {}: {error}",
                directory.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "operator-preseed qualification directory {} must be one direct directory",
            directory.display()
        ));
    }
    validate_qualification_directory_custody(&directory, &metadata)?;
    #[cfg(windows)]
    let directory_custody = iroha_fs::PrivateDirectory::open(&directory)
        .map_err(|error| format!("operator-preseed private directory custody: {error}"))?;
    let directory_handle = open_qualification_directory(&directory).map_err(|error| {
        format!(
            "failed to retain operator-preseed qualification directory {}: {error}",
            directory.display()
        )
    })?;
    if !same_file_snapshot(
        &metadata,
        &native_metadata(&directory_handle).map_err(|error| {
            format!("failed to inspect retained operator-preseed qualification directory: {error}")
        })?,
    ) {
        return Err(
            "operator-preseed qualification directory changed while it was retained".to_owned(),
        );
    }
    let mut recovered = false;
    let mut entry_count = 0_usize;
    for entry in fs::read_dir(&directory).map_err(|error| {
        format!(
            "failed to scan operator-preseed qualification directory {}: {error}",
            directory.display()
        )
    })? {
        entry_count = entry_count
            .checked_add(1)
            .ok_or_else(|| "operator-preseed qualification entry count overflow".to_owned())?;
        if entry_count
            > OPERATOR_PRESEED_STORE_RECEIPT_MAX_COUNT_V1
                .saturating_add(OPERATOR_PRESEED_SESSION_MAX_STORES_V1)
        {
            return Err(
                "operator-preseed qualification directory exceeds its V1 entry bound".to_owned(),
            );
        }
        let entry = entry.map_err(|error| {
            format!("failed to inspect operator-preseed staging entry: {error}")
        })?;
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| {
            "operator-preseed qualification directory contains a non-UTF-8 entry".to_owned()
        })?;
        if !name.starts_with(".qualification.") || !name.ends_with(".tmp") {
            continue;
        }
        let path = entry.path();
        let stage_metadata = named_metadata(&path).map_err(|error| {
            format!(
                "failed to inspect operator-preseed staging file {}: {error}",
                path.display()
            )
        })?;
        if stage_metadata.file_type().is_symlink() || !stage_metadata.is_file() {
            return Err(format!(
                "operator-preseed staging entry {} must be one direct regular file",
                path.display()
            ));
        }
        #[cfg(unix)]
        {
            let effective_uid = unsafe { geteuid() };
            if stage_metadata.uid() != effective_uid
                || stage_metadata.mode() & 0o077 != 0
                || stage_metadata.nlink() != 1
            {
                return Err(format!(
                    "operator-preseed staging file {} must be owned by UID {effective_uid}, owner-only, and have exactly one hard link",
                    path.display()
                ));
            }
        }
        if stage_metadata.len() == 0
            || stage_metadata.len() > OPERATOR_PRESEED_STORE_RECEIPT_MAX_BYTES_V1
        {
            return Err(format!(
                "operator-preseed staging file {} has invalid length",
                path.display()
            ));
        }
        let mut stage_file = open_operator_preseed_file_nofollow(&path).map_err(|error| {
            format!(
                "failed to open operator-preseed staging file {} without following links: {error}",
                path.display()
            )
        })?;
        let opened_metadata = native_metadata(&stage_file).map_err(|error| {
            format!(
                "failed to inspect opened operator-preseed staging file {}: {error}",
                path.display()
            )
        })?;
        validate_private_receipt_file_custody(&path, &opened_metadata)?;
        if !same_file_snapshot(&stage_metadata, &opened_metadata) {
            return Err(format!(
                "operator-preseed staging file {} changed while it was opened",
                path.display()
            ));
        }
        let mut bytes = Vec::new();
        stage_file
            .by_ref()
            .take(OPERATOR_PRESEED_STORE_RECEIPT_MAX_BYTES_V1 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| {
                format!(
                    "failed to read bounded operator-preseed staging file {}: {error}",
                    path.display()
                )
            })?;
        if bytes.is_empty()
            || u64::try_from(bytes.len()).unwrap_or(u64::MAX)
                > OPERATOR_PRESEED_STORE_RECEIPT_MAX_BYTES_V1
        {
            return Err(format!(
                "operator-preseed staging file {} exceeds its V1 byte limit",
                path.display()
            ));
        }
        let read_handle_metadata = native_metadata(&stage_file).map_err(|error| {
            format!(
                "failed to re-inspect opened operator-preseed staging file {}: {error}",
                path.display()
            )
        })?;
        let read_path_metadata = named_metadata(&path).map_err(|error| {
            format!(
                "failed to re-inspect operator-preseed staging path {}: {error}",
                path.display()
            )
        })?;
        validate_private_receipt_file_custody(&path, &read_handle_metadata)?;
        validate_private_receipt_file_custody(&path, &read_path_metadata)?;
        if !same_file_snapshot(&opened_metadata, &read_handle_metadata)
            || !same_file_snapshot(&opened_metadata, &read_path_metadata)
            || read_handle_metadata.len() != u64::try_from(bytes.len()).unwrap_or(u64::MAX)
        {
            return Err(format!(
                "operator-preseed staging file {} changed while it was read",
                path.display()
            ));
        }
        decode_canonical_operator_preseed_receipt(&bytes)?;
        after_stage_read(&path)?;
        let install_path_metadata = named_metadata(&path).map_err(|error| {
            format!(
                "failed to inspect operator-preseed staging path {} before installation: {error}",
                path.display()
            )
        })?;
        let install_handle_metadata = native_metadata(&stage_file).map_err(|error| {
            format!(
                "failed to inspect opened operator-preseed staging file {} before installation: {error}",
                path.display()
            )
        })?;
        validate_private_receipt_file_custody(&path, &install_path_metadata)?;
        validate_private_receipt_file_custody(&path, &install_handle_metadata)?;
        if !same_file_snapshot(&opened_metadata, &install_path_metadata)
            || !same_file_snapshot(&opened_metadata, &install_handle_metadata)
            || install_handle_metadata.len() != u64::try_from(bytes.len()).unwrap_or(u64::MAX)
        {
            return Err(format!(
                "operator-preseed staging file {} changed before installation",
                path.display()
            ));
        }
        let destination = operator_preseed_store_receipt_path(store_root, &bytes);
        let exact_exists = preflight_operator_preseed_store_receipt(store_root, &bytes)?;
        if exact_exists {
            let (_, installed_bytes) = read_operator_preseed_store_receipt(&destination)?;
            if installed_bytes != bytes {
                return Err(format!(
                    "operator-preseed staging file {} conflicts with its final qualification",
                    path.display()
                ));
            }
            fs::remove_file(&path).map_err(|error| {
                format!(
                    "failed to remove recovered operator-preseed staging file {}: {error}",
                    path.display()
                )
            })?;
        } else {
            install_operator_preseed_store_receipt_staging(&path, &destination).map_err(
                |error| {
                    format!(
                        "failed to recover operator-preseed staging file {} to {} without replacement: {error}",
                        path.display(),
                        destination.display()
                    )
                },
            )?;
            let (_, installed_bytes) =
                read_operator_preseed_store_receipt(&destination).map_err(|error| {
                    format!(
                        "failed to verify recovered operator-preseed qualification {}: {error}",
                        destination.display()
                    )
                })?;
            #[cfg(windows)]
            if !same_file_snapshot(
                &native_metadata(&stage_file).map_err(|error| error.to_string())?,
                &named_metadata(&destination).map_err(|error| error.to_string())?,
            ) {
                return Err(
                    "recovered operator-preseed qualification is not the original staging object"
                        .to_owned(),
                );
            }
            if installed_bytes != bytes {
                return Err(format!(
                    "recovered operator-preseed qualification {} differs from the exact decoded staging bytes",
                    destination.display()
                ));
            }
        }
        recovered = true;
    }
    if recovered {
        crate::governance_rooted_fs::sync_directory(&directory_handle).map_err(|error| {
            format!(
                "failed to synchronize recovered operator-preseed qualification directory {}: {error}",
                directory.display()
            )
        })?;
        let current = named_metadata(&directory).map_err(|error| {
            format!(
                "failed to recheck recovered operator-preseed qualification directory {}: {error}",
                directory.display()
            )
        })?;
        if !same_file_snapshot(
            &current,
            &native_metadata(&directory_handle).map_err(|error| {
                format!(
                    "failed to recheck retained operator-preseed qualification directory: {error}"
                )
            })?,
        ) {
            return Err(
                "operator-preseed qualification directory changed during crash recovery".to_owned(),
            );
        }
    }
    #[cfg(windows)]
    directory_custody
        .revalidate()
        .map_err(|error| format!("operator-preseed directory changed during recovery: {error}"))?;
    Ok(())
}

fn open_qualification_directory(path: &Path) -> std::io::Result<fs::File> {
    #[cfg(windows)]
    {
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).custom_flags(0x8220_0000);
        options.open(path)
    }
    #[cfg(not(windows))]
    {
        fs::File::open(path)
    }
}

fn validate_qualification_directory_custody(
    path: &Path,
    metadata: &NativeMetadata,
) -> Result<(), String> {
    #[cfg(unix)]
    {
        let effective_uid = unsafe { geteuid() };
        if metadata.uid() != effective_uid || metadata.mode() & 0o077 != 0 {
            return Err(format!(
                "operator-preseed qualification directory {} must be owned by UID {effective_uid} and owner-only",
                path.display()
            ));
        }
    }
    #[cfg(windows)]
    {
        let directory = iroha_fs::PrivateDirectory::open(path)
            .map_err(|error| format!("operator-preseed private directory custody: {error}"))?;
        if directory.identity().map_err(|error| error.to_string())? != metadata.identity() {
            return Err("operator-preseed qualification directory changed identity".to_owned());
        }
        directory.revalidate().map_err(|error| error.to_string())?;
    }
    #[cfg(not(any(unix, windows)))]
    return Err("operator-preseed custody is unsupported".to_owned());
    Ok(())
}

fn validate_private_receipt_file_custody(
    path: &Path,
    metadata: &NativeMetadata,
) -> Result<(), String> {
    #[cfg(unix)]
    {
        let effective_uid = unsafe { geteuid() };
        if metadata.uid() != effective_uid || metadata.mode() & 0o077 != 0 || metadata.nlink() != 1
        {
            return Err(format!(
                "operator-preseed qualification {} must be owned by UID {effective_uid}, owner-only, and have exactly one hard link",
                path.display()
            ));
        }
    }
    #[cfg(windows)]
    {
        let file = iroha_fs::RetainedFile::open_private(path)
            .map_err(|error| format!("operator-preseed private receipt custody: {error}"))?;
        file.require_current_owner()
            .map_err(|error| error.to_string())?;
        if file.identity().map_err(|error| error.to_string())? != metadata.identity() {
            return Err("operator-preseed qualification changed identity".to_owned());
        }
        file.revalidate().map_err(|error| error.to_string())?;
    }
    #[cfg(not(any(unix, windows)))]
    return Err("operator-preseed custody is unsupported".to_owned());
    Ok(())
}

fn qualification_paths(store_root: &Path, allow_missing: bool) -> Result<Vec<PathBuf>, String> {
    let directory = operator_preseed_store_receipt_dir(store_root);
    let metadata = match named_metadata(&directory) {
        Ok(metadata) => metadata,
        Err(error) if allow_missing && error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Vec::new());
        }
        Err(error) => {
            return Err(format!(
                "failed to inspect operator-preseed qualification directory {}: {error}",
                directory.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "operator-preseed qualification directory {} must be one direct directory",
            directory.display()
        ));
    }
    validate_qualification_directory_custody(&directory, &metadata)?;
    #[cfg(windows)]
    let directory_custody = iroha_fs::PrivateDirectory::open(&directory)
        .map_err(|error| format!("operator-preseed private directory custody: {error}"))?;
    let entries = fs::read_dir(&directory).map_err(|error| {
        format!(
            "failed to read operator-preseed qualification directory {}: {error}",
            directory.display()
        )
    })?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            format!("failed to read operator-preseed qualification entry: {error}")
        })?;
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| {
            "operator-preseed qualification directory contains a non-UTF-8 entry".to_owned()
        })?;
        if name.starts_with(".qualification.") && name.ends_with(".tmp") {
            continue;
        }
        paths.push(entry.path());
    }
    paths.sort();
    if paths.len() > OPERATOR_PRESEED_STORE_RECEIPT_MAX_COUNT_V1 {
        return Err(format!(
            "operator-preseed store has {} qualifications, exceeding the V1 limit of {OPERATOR_PRESEED_STORE_RECEIPT_MAX_COUNT_V1}",
            paths.len()
        ));
    }
    #[cfg(windows)]
    directory_custody
        .revalidate()
        .map_err(|error| error.to_string())?;
    Ok(paths)
}

/// Check whether an exact qualification can be installed without exceeding the V1 bound.
///
/// Returns `true` when the exact content-addressed receipt is already installed. Every retained
/// entry is validated before this function authorizes a new append.
///
/// # Errors
///
/// Rejects invalid custody or contents, a conflicting exact path, or a full qualification set.
pub fn preflight_operator_preseed_store_receipt(
    store_root: &Path,
    receipt_bytes: &[u8],
) -> Result<bool, String> {
    if receipt_bytes.is_empty()
        || u64::try_from(receipt_bytes.len()).unwrap_or(u64::MAX)
            > OPERATOR_PRESEED_STORE_RECEIPT_MAX_BYTES_V1
    {
        return Err("operator-preseed qualification exceeds its V1 byte limit".to_owned());
    }
    let expected: OperatorPreseedSessionReceiptV1 = norito::json::from_slice(receipt_bytes)
        .map_err(|error| format!("failed to decode expected preseed qualification: {error}"))?;
    expected
        .validate()
        .map_err(|error| format!("invalid expected preseed qualification: {error}"))?;
    if norito::json::to_vec(&expected)
        .map_err(|error| format!("failed to re-encode expected preseed qualification: {error}"))?
        != receipt_bytes
    {
        return Err("expected operator-preseed qualification is not canonical JSON".to_owned());
    }
    let destination = operator_preseed_store_receipt_path(store_root, receipt_bytes);
    let paths = qualification_paths(store_root, true)?;
    let mut exact_exists = false;
    for path in &paths {
        let (installed, installed_bytes) = read_operator_preseed_store_receipt(path)?;
        if path == &destination {
            if installed != expected || installed_bytes != receipt_bytes {
                return Err(format!(
                    "content-addressed operator-preseed qualification {} has conflicting bytes",
                    destination.display()
                ));
            }
            exact_exists = true;
        }
    }
    if !exact_exists && paths.len() == OPERATOR_PRESEED_STORE_RECEIPT_MAX_COUNT_V1 {
        return Err(format!(
            "operator-preseed store already retains the V1 maximum of {OPERATOR_PRESEED_STORE_RECEIPT_MAX_COUNT_V1} qualifications"
        ));
    }
    Ok(exact_exists)
}

/// Load every retained content-addressed qualification from one store.
///
/// # Errors
///
/// Rejects a missing/non-canonical directory, an unbounded entry set, or any non-receipt entry.
pub fn read_operator_preseed_store_receipts(
    store_root: &Path,
) -> Result<Vec<(OperatorPreseedSessionReceiptV1, Vec<u8>)>, String> {
    let paths = qualification_paths(store_root, false)?;
    if paths.is_empty() {
        return Err("operator-preseed store has no durable qualifications".to_owned());
    }
    paths
        .iter()
        .map(|path| read_operator_preseed_store_receipt(path))
        .collect()
}

/// Validate every retained qualification against one opened store and local host identity.
///
/// `StorageBackend::new` has already rebuilt its PoR/PDP trees from verified chunk bytes. This
/// check additionally binds every receipt to the exact store root and local validator. Retained
/// receipts are immutable history: old peer, capacity, and retired-artifact records do not block
/// startup. At least one current-peer/current-capacity receipt must still bind a complete exact
/// artifact set before Inrou may advertise the host.
///
/// # Errors
///
/// Rejects malformed history, a foreign store/validator receipt, or the absence of any complete
/// current-peer/current-capacity qualification.
pub fn validate_operator_preseed_store_receipts(
    backend: &StorageBackend,
    configured_max_capacity_bytes: u64,
    local_validator_account_id: &str,
    local_peer_id: &str,
) -> Result<BTreeSet<[u8; 32]>, String> {
    qualified_manifests_after_ingest(
        backend,
        configured_max_capacity_bytes,
        local_validator_account_id,
        local_peer_id,
        &BTreeMap::new(),
    )
}

// A live import may also complete old, partially retired qualifications. Include their
// other members in the predicted allowlist, but require at least one already complete
// current qualification so an unqualified host cannot bootstrap through live ingestion.
fn qualified_manifests_after_ingest(
    backend: &StorageBackend,
    configured_max_capacity_bytes: u64,
    local_validator_account_id: &str,
    local_peer_id: &str,
    pending: &BTreeMap<[u8; 32], ([u8; 32], u64)>,
) -> Result<BTreeSet<[u8; 32]>, String> {
    let canonical_root = fs::canonicalize(backend.root_dir()).map_err(|error| {
        format!(
            "failed to canonicalize opened operator-preseed store {}: {error}",
            backend.root_dir().display()
        )
    })?;
    if canonical_root != backend.root_dir() {
        return Err(format!(
            "opened operator-preseed store root {} is not canonical",
            backend.root_dir().display()
        ));
    }
    let canonical_root_text = canonical_root
        .to_str()
        .ok_or_else(|| "operator-preseed store root must be valid UTF-8".to_owned())?;
    recover_operator_preseed_store_receipt_staging(&canonical_root)?;
    // Keep one decoded receipt at a time. A running validator must not retain the
    // complete raw and decoded qualification history during every import.
    let paths = qualification_paths(&canonical_root, false)?;
    if paths.is_empty() {
        return Err("operator-preseed store has no durable qualifications".to_owned());
    }
    let mut qualified_manifest_digests = BTreeSet::new();
    let mut complete_current_receipts = 0_usize;
    let mut current_candidates = 0_usize;
    let mut candidate_errors = Vec::new();
    for path in paths {
        let (receipt, _) = read_operator_preseed_store_receipt(&path)?;
        if receipt.schema_version != OPERATOR_PRESEED_SESSION_RECEIPT_VERSION_V1
            || receipt.mode != "ingest"
        {
            return Err(
                "durable operator-preseed qualification must be the sole V1 ingest shape"
                    .to_owned(),
            );
        }
        let mut local_matches = receipt.targets.iter().filter(|target| {
            target.store_root == canonical_root_text
                && target.validator_account_id == local_validator_account_id
        });
        let Some(local_target) = local_matches.next() else {
            return Err(
                "operator-preseed qualification does not bind this exact store root and local validator identity"
                    .to_owned(),
            );
        };
        if local_matches.next().is_some() {
            return Err(
                "operator-preseed qualification binds the local store and validator more than once"
                    .to_owned(),
            );
        }
        if local_target.peer_id != local_peer_id
            || receipt.max_capacity_bytes != configured_max_capacity_bytes
        {
            continue;
        }
        current_candidates += 1;
        let mut depends_on_ingest = false;
        let exact_artifacts =
            receipt
                .artifacts
                .iter()
                .try_fold(BTreeSet::new(), |mut manifest_digests, artifact| {
                    let digest = hex::decode(&artifact.manifest_digest_blake3).map_err(|_| {
                        "operator-preseed manifest digest is not lowercase hex".to_owned()
                    })?;
                    let digest: [u8; 32] = digest.try_into().map_err(|_| {
                        "operator-preseed manifest digest is not 32 bytes".to_owned()
                    })?;
                    let (payload_digest, content_length) =
                        if let Some(stored) = backend.manifest_by_digest(&digest) {
                            (*stored.payload_digest(), stored.content_length())
                        } else if let Some(identity) = pending.get(&digest) {
                            depends_on_ingest = true;
                            *identity
                        } else {
                            return Err(format!(
                                "operator-preseed store is missing receipted manifest {}",
                                artifact.manifest_digest_blake3
                            ));
                        };
                    if hex::encode(payload_digest) != artifact.payload_digest_blake3
                        || content_length != artifact.content_length
                    {
                        return Err(format!(
                            "operator-preseed store artifact {} differs from its qualification",
                            artifact.manifest_digest_blake3
                        ));
                    }
                    manifest_digests.insert(digest);
                    Ok::<_, String>(manifest_digests)
                });
        match exact_artifacts {
            Ok(manifest_digests) => {
                if !depends_on_ingest {
                    complete_current_receipts += 1;
                }
                qualified_manifest_digests.extend(manifest_digests);
            }
            Err(error) => candidate_errors.push(error),
        }
    }
    if complete_current_receipts == 0 {
        let detail = if current_candidates == 0 {
            "no retained qualification has the current peer and configured capacity".to_owned()
        } else {
            format!(
                "all {current_candidates} current qualification candidate(s) are incomplete: {}",
                candidate_errors.join("; ")
            )
        };
        return Err(format!(
            "no complete durable operator-preseed qualification is current for this host: {detail}"
        ));
    }
    if qualified_manifest_digests.is_empty() {
        return Err(
            "complete current operator-preseed qualifications must bind at least one manifest"
                .to_owned(),
        );
    }
    qualified_manifest_digests.extend(pending.keys().copied());
    Ok(qualified_manifest_digests)
}

#[cfg(unix)]
fn same_file_snapshot(left: &NativeMetadata, right: &NativeMetadata) -> bool {
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.len() == right.len()
        && left.mode() == right.mode()
        && left.uid() == right.uid()
        && left.gid() == right.gid()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StorageConfig;
    use iroha_config::base::util::Bytes;
    use sorafs_car::{CarBuildPlan, CarWriter, compute_chunk_plan_digest_sha3, compute_por_root};
    use sorafs_manifest::{
        BLAKE3_256_MULTIHASH_CODE, DagCodecId, ManifestBuilder, PinPolicy, StorageClass,
        operator_preseed::{OperatorPreseedArtifactReceiptV1, OperatorPreseedTargetReceiptV1},
    };
    use std::io;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    pub(super) const CAPACITY: u64 = 1024 * 1024;
    pub(super) const VALIDATOR: &str = "validator-a";

    pub(super) fn test_store(temp: &tempfile::TempDir) -> StorageBackend {
        let root = fs::canonicalize(temp.path()).expect("canonical test root");
        StorageBackend::new(
            StorageConfig::builder()
                .enabled(false)
                .data_dir(root.join("store"))
                .max_capacity_bytes(Bytes(CAPACITY))
                .build(),
        )
        .expect("open test operator-preseed store")
    }

    pub(super) fn fixture_manifest(payload: &[u8]) -> (CarBuildPlan, sorafs_manifest::ManifestV1) {
        let plan = CarBuildPlan::single_file(payload).expect("fixture CAR plan");
        let stats = CarWriter::new(&plan, payload)
            .expect("fixture CAR writer")
            .write_to(io::sink())
            .expect("fixture CAR stats");
        let manifest = ManifestBuilder::new()
            .root_cid(stats.root_cids[0].clone())
            .dag_codec(DagCodecId(stats.dag_codec))
            .chunking_from_profile(plan.chunk_profile, BLAKE3_256_MULTIHASH_CODE)
            .chunk_digest_sha3_256(compute_chunk_plan_digest_sha3(&plan.chunks))
            .por_root(compute_por_root(payload, &plan).expect("fixture PoR root"))
            .content_length(plan.content_length)
            .car_digest(*stats.car_archive_digest.as_bytes())
            .car_size(stats.car_size)
            .pin_policy(PinPolicy {
                min_replicas: 1,
                storage_class: StorageClass::Hot,
                retention_epoch: u64::MAX,
            })
            .build()
            .expect("fixture manifest");
        (plan, manifest)
    }

    pub(super) fn ingest_fixture(
        store: &StorageBackend,
        payload: &[u8],
    ) -> OperatorPreseedArtifactReceiptV1 {
        let (plan, manifest) = fixture_manifest(payload);
        let mut reader = payload;
        let manifest_id = store
            .ingest_manifest(&manifest, &plan, &mut reader)
            .expect("ingest fixture manifest");
        let stored = store
            .manifest(&manifest_id)
            .expect("stored fixture manifest");
        OperatorPreseedArtifactReceiptV1 {
            manifest_digest_blake3: hex::encode(stored.manifest_digest()),
            payload_digest_blake3: hex::encode(stored.payload_digest()),
            content_length: stored.content_length(),
            store_count: 1,
        }
    }

    pub(super) fn receipt(
        store_root: &Path,
        peer: &str,
        capacity: u64,
        artifacts: Vec<OperatorPreseedArtifactReceiptV1>,
    ) -> OperatorPreseedSessionReceiptV1 {
        let receipt = OperatorPreseedSessionReceiptV1 {
            schema_version: OPERATOR_PRESEED_SESSION_RECEIPT_VERSION_V1,
            status: "ready".to_owned(),
            mode: "ingest".to_owned(),
            max_capacity_bytes: capacity,
            targets: vec![OperatorPreseedTargetReceiptV1 {
                validator_account_id: VALIDATOR.to_owned(),
                peer_id: peer.to_owned(),
                store_root: store_root
                    .to_str()
                    .expect("test store root is UTF-8")
                    .to_owned(),
            }],
            artifacts,
        };
        receipt.validate().expect("valid test receipt");
        receipt
    }

    pub(super) fn retain_receipt(
        store_root: &Path,
        receipt: &OperatorPreseedSessionReceiptV1,
    ) -> Vec<u8> {
        let directory = operator_preseed_store_receipt_dir(store_root);
        let directory_owner = iroha_fs::PrivateDirectory::open_or_create(&directory)
            .expect("create canonical private qualification directory");
        let bytes = norito::json::to_vec(receipt).expect("encode receipt");
        let path = operator_preseed_store_receipt_path(store_root, &bytes);
        directory_owner
            .write_atomic(
                path.file_name().unwrap(),
                &bytes,
                iroha_fs::PublishMode::CreateNew,
            )
            .expect("retain test qualification");
        bytes
    }

    fn synthetic_artifact(seed: u32) -> OperatorPreseedArtifactReceiptV1 {
        let mut digest = [0_u8; 32];
        for chunk in digest.as_chunks_mut::<4>().0 {
            chunk.copy_from_slice(&seed.to_be_bytes());
        }
        OperatorPreseedArtifactReceiptV1 {
            manifest_digest_blake3: hex::encode(digest),
            payload_digest_blake3: hex::encode([0xA5; 32]),
            content_length: 1,
            store_count: 1,
        }
    }

    #[test]
    fn startup_selects_complete_current_qualification_without_historical_bricking() {
        let temp = tempfile::tempdir().expect("temp dir");
        let store = test_store(&temp);
        let artifact = ingest_fixture(&store, b"qualified current payload");
        let current = receipt(
            store.root_dir(),
            "peer-current",
            CAPACITY,
            vec![artifact.clone()],
        );
        retain_receipt(store.root_dir(), &current);

        let stale_capacity = receipt(
            store.root_dir(),
            "peer-current",
            CAPACITY * 2,
            vec![synthetic_artifact(1)],
        );
        retain_receipt(store.root_dir(), &stale_capacity);
        let stale_peer = receipt(
            store.root_dir(),
            "peer-retired",
            CAPACITY,
            vec![synthetic_artifact(2)],
        );
        retain_receipt(store.root_dir(), &stale_peer);
        let incomplete_current = receipt(
            store.root_dir(),
            "peer-current",
            CAPACITY,
            vec![synthetic_artifact(3)],
        );
        retain_receipt(store.root_dir(), &incomplete_current);

        let allowed =
            validate_operator_preseed_store_receipts(&store, CAPACITY, VALIDATOR, "peer-current")
                .expect("one complete exact current qualification admits startup");
        assert_eq!(
            allowed,
            BTreeSet::from([hex::decode(&artifact.manifest_digest_blake3)
                .expect("artifact digest hex")
                .try_into()
                .expect("32-byte artifact digest")])
        );
        assert!(
            validate_operator_preseed_store_receipts(
                &store,
                CAPACITY,
                VALIDATOR,
                "peer-without-qualification"
            )
            .expect_err("peer rotation requires one exact new qualification")
            .contains("no retained qualification has the current peer")
        );

        let rotated_peer = receipt(
            store.root_dir(),
            "peer-rotated",
            CAPACITY,
            vec![artifact.clone()],
        );
        retain_receipt(store.root_dir(), &rotated_peer);
        validate_operator_preseed_store_receipts(&store, CAPACITY, VALIDATOR, "peer-rotated")
            .expect("peer rotation succeeds after exact requalification");

        let rotated_capacity = receipt(
            store.root_dir(),
            "peer-rotated",
            CAPACITY * 2,
            vec![artifact],
        );
        retain_receipt(store.root_dir(), &rotated_capacity);
        validate_operator_preseed_store_receipts(&store, CAPACITY * 2, VALIDATOR, "peer-rotated")
            .expect("capacity rotation succeeds after exact requalification");
    }

    #[test]
    fn preflight_enforces_the_store_qualification_count_before_install() {
        let temp = tempfile::tempdir().expect("temp dir");
        let store_root = fs::canonicalize(temp.path()).expect("canonical temp root");
        for index in 0..OPERATOR_PRESEED_STORE_RECEIPT_MAX_COUNT_V1 {
            let retained = receipt(
                &store_root,
                &format!("peer-{index:04}"),
                CAPACITY,
                vec![synthetic_artifact(
                    u32::try_from(index).expect("count fits u32"),
                )],
            );
            retain_receipt(&store_root, &retained);
        }
        let next = receipt(
            &store_root,
            "peer-overflow",
            CAPACITY,
            vec![synthetic_artifact(u32::MAX)],
        );
        let bytes = norito::json::to_vec(&next).expect("encode overflow receipt");
        assert!(
            preflight_operator_preseed_store_receipt(&store_root, &bytes)
                .expect_err("the 4097th qualification must fail before store mutation")
                .contains("maximum of 4096 qualifications")
        );
    }

    // Without the metadata checks of the receipt reader, only the open flag refuses the link.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn preseed_open_itself_refuses_final_component_symlink() {
        let temp = tempfile::tempdir().expect("temp dir");
        let target = temp.path().join("target.json");
        let link = temp.path().join("link.json");
        fs::write(&target, b"{}").expect("write symlink target");
        std::os::unix::fs::symlink(&target, &link).expect("link target");
        open_operator_preseed_file_nofollow(&target).expect("open direct file");
        open_operator_preseed_file_nofollow(&link).expect_err("open must not follow the symlink");
    }

    #[cfg(unix)]
    #[test]
    fn qualification_install_is_no_replace_and_same_parent_only() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().expect("temp dir");
        let store_root = fs::canonicalize(temp.path()).expect("canonical temp root");
        let exact = receipt(
            &store_root,
            "peer-current",
            CAPACITY,
            vec![synthetic_artifact(7)],
        );
        let bytes = norito::json::to_vec(&exact).expect("encode receipt");
        let directory = operator_preseed_store_receipt_dir(&store_root);
        fs::create_dir(&directory).expect("create qualification directory");
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .expect("set qualification directory mode");
        let destination = operator_preseed_store_receipt_path(&store_root, &bytes);
        fs::write(&destination, b"existing").expect("write existing destination");
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o600))
            .expect("set destination mode");
        let staging = directory.join(".qualification.1.0.tmp");
        fs::write(&staging, &bytes).expect("write staging receipt");
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o600)).expect("set staging mode");
        assert!(install_operator_preseed_store_receipt_staging(&staging, &destination).is_err());
        assert_eq!(
            fs::read(&destination).expect("read destination"),
            b"existing"
        );
        assert!(staging.exists());

        let other = store_root
            .join("other")
            .join(destination.file_name().expect("file name"));
        fs::create_dir(other.parent().expect("other parent")).expect("create other parent");
        assert!(install_operator_preseed_store_receipt_staging(&staging, &other).is_err());

        let linked_store = store_root.join("linked-store");
        let real_directory = store_root.join("substituted-qualification-directory");
        fs::create_dir(&linked_store).expect("create linked store root");
        fs::create_dir(&real_directory).expect("create substituted qualification directory");
        fs::set_permissions(&real_directory, fs::Permissions::from_mode(0o700))
            .expect("set substituted qualification directory mode");
        let linked_directory = operator_preseed_store_receipt_dir(&linked_store);
        symlink(&real_directory, &linked_directory).expect("link qualification parent");
        let linked_staging = linked_directory.join(".qualification.3.0.tmp");
        fs::write(&linked_staging, &bytes).expect("write staging through linked parent");
        fs::set_permissions(&linked_staging, fs::Permissions::from_mode(0o600))
            .expect("set linked staging mode");
        let linked_destination = operator_preseed_store_receipt_path(&linked_store, &bytes);
        assert!(
            install_operator_preseed_store_receipt_staging(&linked_staging, &linked_destination)
                .is_err(),
            "exclusive installation must not follow a substituted parent symlink"
        );
    }

    #[cfg(unix)]
    #[test]
    fn qualification_custody_and_crash_stage_recovery_fail_closed() {
        let temp = tempfile::tempdir().expect("temp dir");
        let store_root = fs::canonicalize(temp.path()).expect("canonical temp root");
        let exact = receipt(
            &store_root,
            "peer-current",
            CAPACITY,
            vec![synthetic_artifact(9)],
        );
        let bytes = norito::json::to_vec(&exact).expect("encode receipt");
        let directory = operator_preseed_store_receipt_dir(&store_root);
        fs::create_dir(&directory).expect("create qualification directory");
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .expect("set qualification directory mode");
        let staging = directory.join(".qualification.2.0.tmp");
        fs::write(&staging, &bytes).expect("write crash staging receipt");
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o600)).expect("set staging mode");
        recover_operator_preseed_store_receipt_staging(&store_root)
            .expect("recover exact crash staging receipt");
        assert!(!staging.exists());
        let destination = operator_preseed_store_receipt_path(&store_root, &bytes);
        assert_eq!(
            fs::read(&destination).expect("read recovered receipt"),
            bytes
        );

        let raced = receipt(
            &store_root,
            "peer-raced",
            CAPACITY,
            vec![synthetic_artifact(10)],
        );
        let raced_bytes = norito::json::to_vec(&raced).expect("encode raced receipt");
        let substituted = receipt(
            &store_root,
            "peer-substituted",
            CAPACITY,
            vec![synthetic_artifact(11)],
        );
        let substituted_bytes =
            norito::json::to_vec(&substituted).expect("encode substituted receipt");
        let raced_staging = directory.join(".qualification.3.0.tmp");
        fs::write(&raced_staging, &raced_bytes).expect("write raced staging receipt");
        fs::set_permissions(&raced_staging, fs::Permissions::from_mode(0o600))
            .expect("set raced staging mode");
        let error = recover_operator_preseed_store_receipt_staging_with_hook(&store_root, |path| {
            fs::remove_file(path).map_err(|error| error.to_string())?;
            fs::write(path, &substituted_bytes).map_err(|error| error.to_string())?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                .map_err(|error| error.to_string())?;
            Ok(())
        })
        .expect_err("same-UID staging pathname substitution must fail closed");
        assert!(
            error.contains("changed before installation")
                || error.contains("exactly one hard link"),
            "{error}"
        );
        assert!(
            !operator_preseed_store_receipt_path(&store_root, &raced_bytes).exists(),
            "substituted staging bytes must not install under the decoded digest"
        );
        fs::remove_file(&raced_staging).expect("remove rejected substituted staging file");

        let oversized_staging = directory.join(".qualification.4.0.tmp");
        fs::write(
            &oversized_staging,
            vec![0_u8; OPERATOR_PRESEED_STORE_RECEIPT_MAX_BYTES_V1 as usize + 1],
        )
        .expect("write oversized staging receipt");
        fs::set_permissions(&oversized_staging, fs::Permissions::from_mode(0o600))
            .expect("set oversized staging mode");
        let error = recover_operator_preseed_store_receipt_staging(&store_root)
            .expect_err("oversized crash staging must fail before decoding");
        assert!(error.contains("invalid length"), "{error}");
        fs::remove_file(&oversized_staging).expect("remove rejected oversized staging file");

        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755))
            .expect("weaken directory mode");
        assert!(
            read_operator_preseed_store_receipts(&store_root)
                .expect_err("non-owner-only qualification directory must fail")
                .contains("owner-only")
        );
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .expect("restore directory mode");
        let extra_link = store_root.join("qualification-hardlink");
        fs::hard_link(&destination, &extra_link).expect("hard-link qualification");
        assert!(
            read_operator_preseed_store_receipts(&store_root)
                .expect_err("multiply linked qualification must fail")
                .contains("exactly one hard link")
        );
    }
    #[cfg(windows)]
    fn change_everyone_read(path: &Path, grant: bool) {
        assert!(
            std::process::Command::new("icacls")
                .arg(path)
                .arg(if grant { "/grant" } else { "/remove:g" })
                .arg(if grant { "*S-1-1-0:R" } else { "*S-1-1-0" })
                .status()
                .unwrap()
                .success()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_qualification_custody_rejects_private_acl_drift_and_hardlinks() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let receipt = receipt(
            &root,
            "peer-current",
            CAPACITY,
            vec![synthetic_artifact(17)],
        );
        let bytes = retain_receipt(&root, &receipt);
        let directory = operator_preseed_store_receipt_dir(&root);
        let path = operator_preseed_store_receipt_path(&root, &bytes);
        assert_eq!(read_operator_preseed_store_receipt(&path).unwrap().1, bytes);
        for changed in [&path, &directory] {
            change_everyone_read(changed, true);
            assert!(read_operator_preseed_store_receipts(&root).is_err());
            change_everyone_read(changed, false);
        }
        let alias = root.join("alias");
        fs::hard_link(&path, &alias).unwrap();
        assert!(read_operator_preseed_store_receipt(&path).is_err());
        fs::remove_file(alias).unwrap();
        assert_eq!(read_operator_preseed_store_receipt(&path).unwrap().1, bytes);
    }

    #[cfg(windows)]
    #[test]
    fn windows_qualification_recovery_retains_original_identity_and_rejects_substitution() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let receipt = receipt(
            &root,
            "peer-current",
            CAPACITY,
            vec![synthetic_artifact(19)],
        );
        let bytes = norito::json::to_vec(&receipt).unwrap();
        let directory =
            iroha_fs::PrivateDirectory::open_or_create(operator_preseed_store_receipt_dir(&root))
                .unwrap();
        let staging_name = ".qualification.2.0.tmp";
        let staging = directory.path().join(staging_name);
        directory
            .write_atomic(staging_name, &bytes, iroha_fs::PublishMode::CreateNew)
            .unwrap();
        let identity = named_metadata(&staging).unwrap().identity();
        recover_operator_preseed_store_receipt_staging(&root).unwrap();
        let destination = operator_preseed_store_receipt_path(&root, &bytes);
        assert_eq!(named_metadata(&destination).unwrap().identity(), identity);
        assert_eq!(
            read_operator_preseed_store_receipt(&destination).unwrap().1,
            bytes
        );
        directory
            .write_atomic(staging_name, &bytes, iroha_fs::PublishMode::CreateNew)
            .unwrap();
        let result = recover_operator_preseed_store_receipt_staging_with_hook(&root, |path| {
            fs::rename(path, directory.path().join("preserved-original"))
                .map_err(|error| error.to_string())?;
            directory
                .write_atomic(staging_name, &bytes, iroha_fs::PublishMode::CreateNew)
                .map_err(|error| error.to_string())
        });
        assert!(result.is_err());
        assert!(staging.exists());
        assert!(directory.path().join("preserved-original").exists());
    }

    #[cfg(windows)]
    #[test]
    fn windows_equal_bytes_in_distinct_files_have_distinct_snapshots() {
        let temp = tempfile::tempdir().unwrap();
        let directory =
            iroha_fs::PrivateDirectory::open_or_create(temp.path().join("private")).unwrap();
        for name in ["one", "two"] {
            directory
                .write_atomic(name, b"equal", iroha_fs::PublishMode::CreateNew)
                .unwrap();
        }
        assert!(!same_file_snapshot(
            &named_metadata(directory.path().join("one")).unwrap(),
            &named_metadata(directory.path().join("two")).unwrap()
        ));
        let inherited = temp.path().join("inherited");
        fs::create_dir(&inherited).unwrap();
        assert!(
            validate_qualification_directory_custody(
                &inherited,
                &named_metadata(&inherited).unwrap()
            )
            .is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_qualification_install_never_replaces_or_follows_a_junction_parent() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let receipt = receipt(
            &root,
            "peer-current",
            CAPACITY,
            vec![synthetic_artifact(23)],
        );
        let bytes = norito::json::to_vec(&receipt).unwrap();
        let directory =
            iroha_fs::PrivateDirectory::open_or_create(operator_preseed_store_receipt_dir(&root))
                .unwrap();
        let destination = operator_preseed_store_receipt_path(&root, &bytes);
        directory
            .write_atomic(
                destination.file_name().unwrap(),
                b"original",
                iroha_fs::PublishMode::CreateNew,
            )
            .unwrap();
        let staging = directory.path().join(".qualification.3.0.tmp");
        directory
            .write_atomic(
                staging.file_name().unwrap(),
                &bytes,
                iroha_fs::PublishMode::CreateNew,
            )
            .unwrap();
        assert!(install_operator_preseed_store_receipt_staging(&staging, &destination).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"original");
        assert_eq!(fs::read(&staging).unwrap(), bytes);
        let linked_store = root.join("linked-store");
        fs::create_dir(&linked_store).unwrap();
        let junction = operator_preseed_store_receipt_dir(&linked_store);
        assert!(
            std::process::Command::new("cmd")
                .arg("/C")
                .arg("mklink")
                .arg("/J")
                .arg(&junction)
                .arg(directory.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(
            install_operator_preseed_store_receipt_staging(
                &junction.join(staging.file_name().unwrap()),
                &junction.join(format!("{}.json", "ab".repeat(32))),
            )
            .is_err()
        );
        assert_eq!(fs::read(&staging).unwrap(), bytes);
    }
}

#[cfg(windows)]
fn same_file_snapshot(left: &NativeMetadata, right: &NativeMetadata) -> bool {
    left.identity() == right.identity()
        && left.links() == right.links()
        && left.len() == right.len()
        && left.file_attributes() == right.file_attributes()
        && left.creation_time() == right.creation_time()
        && left.last_write_time() == right.last_write_time()
}
#[cfg(not(any(unix, windows)))]
fn same_file_snapshot(_left: &NativeMetadata, _right: &NativeMetadata) -> bool {
    false
}
