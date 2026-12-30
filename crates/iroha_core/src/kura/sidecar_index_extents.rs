//! Sparse storage for the canonical zero slots in a height-indexed sidecar.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};

/// Extend from the known aligned EOF. A filesystem may allocate the zero slots
/// physically; on Apple platforms release their complete interior pages.
pub(super) fn extend_gap(index: &File, start: u64, end: u64) -> io::Result<()> {
    if start > end || index.metadata()?.len() != start {
        return Err(io::ErrorKind::InvalidData.into());
    }
    index.set_len(end)?;
    #[cfg(target_vendor = "apple")]
    release_zero_pages(index, start, end)?;
    Ok(())
}

#[cfg(target_vendor = "apple")]
#[allow(unsafe_code, reason = "Darwin exposes F_PUNCHHOLE through fcntl")]
fn release_zero_pages(file: &File, start: u64, end: u64) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // APFS requires block-aligned ranges. Leave boundary pages holding entries
    // intact. A volume that declines this alignment keeps the logical zeros.
    const PAGE: u64 = 4096;
    let Some(start) = start.checked_next_multiple_of(PAGE) else {
        return Ok(());
    };
    let end = end - end % PAGE;
    if end <= start {
        return Ok(());
    }
    let range = libc::fpunchhole_t {
        fp_flags: 0,
        reserved: 0,
        fp_offset: i64::try_from(start).map_err(io::Error::other)?,
        fp_length: i64::try_from(end - start).map_err(io::Error::other)?,
    };
    // SAFETY: the file stays open and range points to the initialized Darwin
    // request until the synchronous syscall returns.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PUNCHHOLE, &raw const range) } < 0 {
        let error = io::Error::last_os_error();
        if !matches!(
            error.raw_os_error(),
            Some(
                libc::ENOTSUP
                    | libc::EOPNOTSUPP
                    | libc::ENOTTY
                    | libc::EINVAL
                    | libc::ENOSYS
                    | libc::EPERM
                    | libc::EACCES
            )
        ) {
            return Err(error);
        }
    }
    Ok(())
}

/// Extend an unpublished prepend index after its header and first entry, then
/// copy the original entries into their new positions. Read every source byte
/// so a truncated original cannot become a valid zero slot.
pub(super) fn copy_prepend_suffix(
    mut source: &File,
    mut output: &File,
    suffix_start: u64,
    length: u64,
) -> io::Result<()> {
    let prefix = output.stream_position()?;
    let end = suffix_start
        .checked_add(length)
        .ok_or(io::ErrorKind::InvalidInput)?;
    if suffix_start < prefix {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // A previous failed attempt can leave nonzero bytes in the same staging file.
    output.set_len(prefix)?;
    output.set_len(end)?;
    let mut buffer = [0u8; 8192];
    let mut written = prefix;
    let mut position = suffix_start;
    while position < end {
        let count = (end - position).min(buffer.len() as u64) as usize;
        let chunk = &mut buffer[..count];
        source.read_exact(chunk)?;
        if chunk.iter().any(|&byte| byte != 0) {
            if written < position {
                #[cfg(target_vendor = "apple")]
                release_zero_pages(output, written, position)?;
                output.seek(SeekFrom::Start(position))?;
            }
            output.write_all(chunk)?;
            written = position + count as u64;
        }
        position += count as u64;
    }
    #[cfg(target_vendor = "apple")]
    release_zero_pages(output, written, end)?;
    Ok(())
}

/// Probe one 64 KiB hole on the fixture's volume, independently of both index
/// writers. Some volumes allocate zero extensions even after accepting a seek.
#[cfg(all(test, unix))]
pub(super) fn volume_supports_small_holes(directory: &std::path::Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;

    let mut probe = tempfile::tempfile_in(directory)?;
    probe.write_all(&[0x55; 48])?;
    let end = 48 + 64 * 1024;
    probe.set_len(end)?;
    probe.seek(SeekFrom::Start(end))?;
    probe.write_all(&[0x55; 16])?;
    #[cfg(target_vendor = "apple")]
    release_zero_pages(&probe, 48, end)?;
    probe.sync_all()?;
    Ok(probe.metadata()?.blocks() * 512 < 32 * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepend_retry_clears_old_staging_bytes_and_copies_the_exact_suffix() {
        let mut original = tempfile::tempfile().unwrap();
        let mut entries = vec![0; 3 * 8192 + 16];
        entries[8192] = 19;
        entries[3 * 8192] = 23;
        original.write_all(&entries).unwrap();
        let mut staged = tempfile::tempfile().unwrap();
        staged.write_all(&vec![0xff; 5 * 8192]).unwrap();
        let start = 8192;
        // First attempt encounters a short source after writing part of the suffix.
        original.rewind().unwrap();
        staged.seek(SeekFrom::Start(16)).unwrap();
        let error =
            copy_prepend_suffix(&original, &staged, start, entries.len() as u64 + 1).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        original.rewind().unwrap();
        staged.seek(SeekFrom::Start(16)).unwrap();
        copy_prepend_suffix(&original, &staged, start, entries.len() as u64).unwrap();
        let mut expected = vec![0; start as usize];
        expected[..16].fill(0xff);
        expected.extend_from_slice(&entries);
        staged.rewind().unwrap();
        let mut actual = Vec::new();
        staged.read_to_end(&mut actual).unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn extend_gap_starts_at_eof_and_preserves_unaligned_boundary_entries() {
        let mut index = tempfile::tempfile().unwrap();
        index.write_all(&[0xff; 48]).unwrap();
        assert!(extend_gap(&index, 16, 32).is_err());
        assert!(extend_gap(&index, 48, 16).is_err());
        let end = 48 + 4096 * 16;
        extend_gap(&index, 48, end).unwrap();
        index.seek(SeekFrom::Start(end)).unwrap();
        index.write_all(&[0x55; 16]).unwrap();
        let mut bytes = Vec::new();
        index.rewind().unwrap();
        index.read_to_end(&mut bytes).unwrap();
        assert_eq!(&bytes[..48], &[0xff; 48]);
        assert!(bytes[48..end as usize].iter().all(|&b| b == 0));
        assert_eq!(&bytes[end as usize..], &[0x55; 16]);
    }
}
