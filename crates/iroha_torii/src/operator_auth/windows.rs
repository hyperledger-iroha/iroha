//! NTFS credential custody using the shared private-directory implementation.

use std::{fs::File, io, path::Path};

use iroha_fs::{PrivateDirectory, PublishMode};

use super::{
    CREDENTIAL_LOCK_FILENAME, CREDENTIALS_FILENAME, CredentialPersistence, OperatorAuthError,
};

/// The writer excludes writable and delete opens. Retain the entire ancestor
/// chain alongside it so the credential store cannot be moved out from under it.
pub(super) struct CredentialStoreLock {
    _writer: File,
    pub(super) directory: PrivateDirectory,
}

fn store_parent(path: &Path) -> Result<&Path, String> {
    if path.file_name() != Some(CREDENTIALS_FILENAME.as_ref()) {
        return Err("invalid credential filename".to_owned());
    }
    path.parent()
        .ok_or_else(|| "credentials path has no parent".to_owned())
}

pub(super) fn acquire_credential_store_lock(
    path: &Path,
) -> Result<Option<CredentialStoreLock>, String> {
    let directory = PrivateDirectory::open_or_create(store_parent(path)?)
        .map_err(|error| format!("failed to open private credential directory: {error}"))?;
    let writer = directory
        .open_ownership_lock(CREDENTIAL_LOCK_FILENAME)
        .map_err(|error| format!("failed to open private credential-store lock: {error}"))?;
    writer
        .try_lock()
        .map_err(|error| format!("failed to lock credential store: {error}"))?;
    if writer.metadata().map_err(|error| error.to_string())?.len() != 0 {
        return Err("credential-store lock must be empty".to_owned());
    }
    directory
        .require_same_lock(CREDENTIAL_LOCK_FILENAME, &writer)
        .map_err(|error| format!("credential-store lock failed revalidation: {error}"))?;
    Ok(Some(CredentialStoreLock {
        _writer: writer,
        directory,
    }))
}

pub(super) fn read_credentials_file(
    path: &Path,
    maximum_bytes: u64,
) -> Result<Option<Vec<u8>>, String> {
    let maximum =
        usize::try_from(maximum_bytes).map_err(|_| "credential file bound exceeds usize")?;
    let directory = PrivateDirectory::open(store_parent(path)?)
        .map_err(|error| format!("failed to open private credential directory: {error}"))?;
    directory
        .read_optional(CREDENTIALS_FILENAME, maximum)
        .map(|contents| contents.map(|bytes| bytes.to_vec()))
        .map_err(|error| format!("failed to read private credential file: {error}"))
}

pub(super) fn persist_credentials_file(
    path: &Path,
    body: &[u8],
) -> Result<CredentialPersistence, OperatorAuthError> {
    let parent = store_parent(path).map_err(OperatorAuthError::persistence_failure)?;
    let directory = PrivateDirectory::open(parent).map_err(|error| {
        OperatorAuthError::persistence_failure(format!(
            "failed to open private credential directory: {error}"
        ))
    })?;
    let mode = match directory.open_read(CREDENTIALS_FILENAME) {
        Ok(_) => PublishMode::Replace,
        Err(error) if error.kind() == io::ErrorKind::NotFound => PublishMode::CreateNew,
        Err(error) => {
            return Err(OperatorAuthError::persistence_failure(format!(
                "failed to validate the existing credential file: {error}"
            )));
        }
    };
    // A write-through rename may become visible even if a later durability
    // check fails. Never authorize against the previous in-memory state then.
    let publication = directory.write_atomic(CREDENTIALS_FILENAME, body, mode);
    if !directory
        .read(CREDENTIALS_FILENAME, body.len())
        .is_ok_and(|bytes| bytes.as_slice() == body)
    {
        return Ok(CredentialPersistence::StateUncertain(
            OperatorAuthError::persistence_failure(
                "could not confirm the private credential publication",
            ),
        ));
    }
    match publication {
        Ok(()) => Ok(CredentialPersistence::Durable),
        Err(error) => Ok(CredentialPersistence::CommittedWithError(
            OperatorAuthError::persistence_failure(format!(
                "credential publication is visible but its durable commit is uncertain: {error}"
            )),
        )),
    }
}
