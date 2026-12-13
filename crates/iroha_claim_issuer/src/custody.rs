//! File custody shared by the one-time handoff and the issuer journal.
//! Use an operator-owned directory. On Unix no group or other access is
//! permitted, even when retrying a previously published file.

use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    path::Path,
};

use norito::core::{Header, WireLayout, max_archive_len, payload_padding_for_layout};

/// Exclusively create an owner-only custody file.
///
/// # Errors
/// Refuses any existing path or a failed filesystem operation.
pub fn create(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

fn check_file(metadata: &Metadata) -> io::Result<()> {
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular custody file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "custody file is not owner-only",
            ));
        }
    }
    Ok(())
}

pub(crate) fn open(path: &Path, write: bool) -> io::Result<File> {
    check_file(&fs::symlink_metadata(path)?)?;
    let file = File::options().read(true).write(write).open(path)?;
    check_file(&file.metadata()?)?;
    Ok(file)
}

/// Check the complete frame limit used by the canonical Norito reader.
///
/// # Errors
/// Rejects oversized input before allocating or replacing durable data.
pub fn check_size<T>(length: u64) -> io::Result<()> {
    let framing = Header::SIZE + payload_padding_for_layout::<T>(WireLayout::Compact);
    if length > max_archive_len().saturating_add(framing as u64) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "custody frame exceeds the Norito archive limit",
        ));
    }
    Ok(())
}

/// Read a bounded frame from an operator-owned regular file.
///
/// # Errors
/// Rejects symlinks, excessive length, insecure permissions or a length change.
pub fn read_frame<T>(path: &Path) -> io::Result<Vec<u8>> {
    let file = open(path, false)?;
    let length = file.metadata()?.len();
    check_size::<T>(length)?;
    let mut bytes = Vec::new();
    file.take(length.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != length {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "custody file length changed while reading",
        ));
    }
    Ok(bytes)
}
