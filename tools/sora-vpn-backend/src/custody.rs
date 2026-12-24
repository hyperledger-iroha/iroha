//! Ownership and permission checks for files the backend trusts.
use crate::error::BackendError;
use std::{
    fs::{self, OpenOptions},
    io::Read as _,
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _},
    path::PathBuf,
};

const VPN_BACKEND_BOOTSTRAP_SECRET_FILE_MAX_BYTES_V1: usize = 66;

pub(crate) fn zeroize_secret(secret: &mut [u8; 32]) {
    secret.fill(0);
    std::hint::black_box(secret);
}
pub(crate) fn read_bootstrap_secret(path: &std::path::Path) -> Result<[u8; 32], BackendError> {
    let mut raw = read_bounded_private_file(
        path,
        VPN_BACKEND_BOOTSTRAP_SECRET_FILE_MAX_BYTES_V1,
        "VPN backend bootstrap secret",
    )?;
    parse_bootstrap_secret(&mut raw)
}
fn parse_bootstrap_secret(raw: &mut [u8]) -> Result<[u8; 32], BackendError> {
    let mut decoded = [0u8; 32];
    let parsed = (|| {
        if raw.len() != 64
            || !raw
                .iter()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
        {
            return Err(BackendError::InvalidConfig(
                "bootstrap secret file must contain exactly 64 lowercase hexadecimal characters with no whitespace"
                    .to_owned(),
            ));
        }
        hex::decode_to_slice(&*raw, &mut decoded).map_err(|error| {
            BackendError::InvalidConfig(format!("invalid bootstrap secret file hex: {error}"))
        })?;
        if decoded.iter().all(|byte| *byte == 0) {
            return Err(BackendError::InvalidConfig(
                "bootstrap secret must not be the all-zero value".to_owned(),
            ));
        }
        Ok(())
    })();
    raw.fill(0);
    std::hint::black_box(&mut *raw);
    match parsed {
        Ok(()) => {
            let secret = decoded;
            decoded.fill(0);
            std::hint::black_box(&mut decoded);
            Ok(secret)
        }
        Err(error) => {
            decoded.fill(0);
            std::hint::black_box(&mut decoded);
            Err(error)
        }
    }
}
fn read_bounded_private_file(
    path: &std::path::Path,
    maximum: usize,
    artifact: &str,
) -> Result<Vec<u8>, BackendError> {
    let path = trusted_private_file_path(path, artifact)?;
    let before = fs::symlink_metadata(&path)?;
    validate_private_file_metadata(&before, artifact)?;
    if before.len() > u64::try_from(maximum).unwrap_or(u64::MAX) {
        return Err(BackendError::InvalidConfig(format!(
            "{artifact} exceeds the first-release {maximum}-byte limit"
        )));
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(&path)?;
    let opened = file.metadata()?;
    validate_private_file_metadata(&opened, artifact)?;
    if before.dev() != opened.dev()
        || before.ino() != opened.ino()
        || before.len() != opened.len()
        || before.mode() != opened.mode()
    {
        return Err(BackendError::InvalidConfig(format!(
            "{artifact} changed between inspection and open"
        )));
    }
    let expected_len = usize::try_from(opened.len()).map_err(|_| {
        BackendError::InvalidConfig(format!("{artifact} length is not representable"))
    })?;
    let mut bytes = SensitiveReadBuffer(vec![0u8; expected_len]);
    file.read_exact(&mut bytes.0)?;
    let mut growth = SensitiveReadProbe([0u8; 1]);
    if file.read(&mut growth.0)? != 0 {
        return Err(BackendError::InvalidConfig(format!(
            "{artifact} grew while being read"
        )));
    }
    let after = file.metadata()?;
    let after_path = fs::symlink_metadata(&path)?;
    validate_private_file_metadata(&after, artifact)?;
    validate_private_file_metadata(&after_path, artifact)?;
    if opened.dev() != after.dev()
        || opened.ino() != after.ino()
        || opened.len() != after.len()
        || opened.mode() != after.mode()
        || opened.dev() != after_path.dev()
        || opened.ino() != after_path.ino()
        || opened.len() != after_path.len()
        || opened.mode() != after_path.mode()
    {
        return Err(BackendError::InvalidConfig(format!(
            "{artifact} changed while being read"
        )));
    }
    Ok(bytes.into_vec())
}
struct SensitiveReadBuffer(Vec<u8>);
impl SensitiveReadBuffer {
    fn clear(&mut self) {
        self.0.fill(0);
        std::hint::black_box(self.0.as_mut_slice());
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
        self.0.fill(0);
        std::hint::black_box(&mut self.0);
    }
}
impl Drop for SensitiveReadProbe {
    fn drop(&mut self) {
        self.clear();
    }
}
fn trusted_private_file_path(
    path: &std::path::Path,
    artifact: &str,
) -> Result<PathBuf, BackendError> {
    if !path.is_absolute() {
        return Err(BackendError::InvalidConfig(format!(
            "{artifact} path must be absolute"
        )));
    }
    let name = path
        .file_name()
        .ok_or_else(|| BackendError::InvalidConfig(format!("{artifact} path must name a file")))?;
    let parent = path.parent().ok_or_else(|| {
        BackendError::InvalidConfig(format!("{artifact} path must have a parent directory"))
    })?;
    let canonical_parent = fs::canonicalize(parent)?;
    if canonical_parent != parent {
        return Err(BackendError::InvalidConfig(format!(
            "{artifact} parent {} must not contain symbolic links or traversal",
            parent.display()
        )));
    }
    validate_trusted_directory_chain(&canonical_parent, artifact)?;
    Ok(canonical_parent.join(name))
}
pub(crate) fn validate_trusted_directory_chain(
    directory: &std::path::Path,
    artifact: &str,
) -> Result<(), BackendError> {
    let effective_uid = unsafe { nix::libc::geteuid() };
    for ancestor in directory.ancestors() {
        let metadata = fs::symlink_metadata(ancestor)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(BackendError::InvalidConfig(format!(
                "{artifact} parent {} must be a direct directory",
                ancestor.display()
            )));
        }
        if metadata.uid() != effective_uid && metadata.uid() != 0 {
            return Err(BackendError::InvalidConfig(format!(
                "{artifact} parent {} must be owned by the effective user or root",
                ancestor.display()
            )));
        }
        let root_owned_sticky_boundary = metadata.uid() == 0 && metadata.mode() & 0o1000 != 0;
        if metadata.mode() & 0o022 != 0 && !root_owned_sticky_boundary {
            return Err(BackendError::InvalidConfig(format!(
                "{artifact} parent {} must not be group- or other-writable",
                ancestor.display()
            )));
        }
    }
    Ok(())
}
fn validate_private_file_metadata(
    metadata: &fs::Metadata,
    artifact: &str,
) -> Result<(), BackendError> {
    let effective_uid = unsafe { nix::libc::geteuid() };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(BackendError::InvalidConfig(format!(
            "{artifact} must be a direct regular file"
        )));
    }
    if metadata.uid() != effective_uid && metadata.uid() != 0 {
        return Err(BackendError::InvalidConfig(format!(
            "{artifact} must be owned by the effective user or root"
        )));
    }
    if metadata.nlink() != 1 || metadata.mode() & 0o077 != 0 {
        return Err(BackendError::InvalidConfig(format!(
            "{artifact} must have one link and no group or other permissions"
        )));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::write_secret;
    use std::os::unix::fs::PermissionsExt as _;
    #[test]
    fn secret_buffers_are_cleared() {
        let mut secret = [0xA5; 32];
        zeroize_secret(&mut secret);
        assert_eq!(secret, [0; 32]);

        let mut buffer = SensitiveReadBuffer(vec![0xA5; 32]);
        buffer.clear();
        assert!(buffer.0.iter().all(|byte| *byte == 0));

        let mut probe = SensitiveReadProbe([0xA5]);
        probe.clear();
        assert_eq!(probe.0, [0]);
    }
    #[test]
    fn private_bootstrap_secret_rejects_permissions_and_symlinks() {
        use std::os::unix::fs::symlink;
        let (directory, path) = write_secret(0xA5);
        assert_eq!(
            read_bootstrap_secret(&path).expect("private secret"),
            [0xA5; 32]
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640))
            .expect("make secret group-readable");
        assert!(read_bootstrap_secret(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .expect("protect secret again");
        let link = directory.path().join("bootstrap-link.hex");
        symlink(&path, &link).expect("create secret symlink");
        assert!(read_bootstrap_secret(&link).is_err());
    }
    #[test]
    fn bootstrap_secret_parser_requires_canonical_nonzero_hex_and_wipes_input() {
        let mut valid = "a5".repeat(32).into_bytes();
        assert_eq!(
            parse_bootstrap_secret(&mut valid).expect("canonical secret"),
            [0xA5; 32]
        );
        assert!(valid.iter().all(|byte| *byte == 0));

        for (contents, expected) in [
            ("A5".repeat(32).into_bytes(), "lowercase"),
            (format!("{}\n", "a5".repeat(32)).into_bytes(), "whitespace"),
            (format!(" {}", "a5".repeat(32)).into_bytes(), "whitespace"),
            ("00".repeat(32).into_bytes(), "all-zero"),
        ] {
            let mut contents = contents;
            let error = parse_bootstrap_secret(&mut contents)
                .expect_err("noncanonical bootstrap secret must fail closed");
            assert!(
                error.to_string().contains(expected),
                "unexpected {expected} error: {error}"
            );
            assert!(contents.iter().all(|byte| *byte == 0));
        }
    }
}
