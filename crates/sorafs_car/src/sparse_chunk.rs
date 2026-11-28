//! Sparse writes into fresh private chunk files. Chunk commitments cover every logical byte.

use std::{
    fs::File,
    io::{self, Seek as _, SeekFrom, Write as _},
    ops::Range,
};

const PAGE: usize = 4096;
const ZERO_PAGE: [u8; PAGE] = [0; PAGE];
const MIN_HOLE: usize = 64 * 1024;

/// Runs of complete zero pages, aligned from EOF so an exact 64 KiB tail always qualifies.
fn zero_extents(data: &[u8]) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut pages = data.rchunks(PAGE).rev().peekable();
    let mut offset = 0;
    std::iter::from_fn(move || {
        while let Some(page) = pages.next() {
            let mut start = offset;
            offset += page.len();
            if page != &ZERO_PAGE[..page.len()] {
                continue;
            }
            while let Some(page) = pages.next_if(|page| **page == ZERO_PAGE[..page.len()]) {
                offset += page.len();
            }
            if offset - start >= MIN_HOLE {
                // End the dense prefix at its last nonzero byte. APFS may allocate a
                // whole extension after a block-aligned write, so leave that block partial.
                if offset == data.len() && start != 0 {
                    start = data[..start]
                        .iter()
                        .rposition(|&byte| byte != 0)
                        .expect("the preceding page contains data")
                        + 1;
                    if cfg!(target_vendor = "apple") && start.is_multiple_of(PAGE) {
                        start += 1;
                    }
                }
                return Some(start..offset);
            }
        }
        None
    })
}

/// Write to a newly created, empty regular file. All dense spans use ordinary writes.
/// A seek between writes reads back as zeros, including on filesystems that allocate it.
pub(super) fn write_staged_chunk_bytes(file: &mut File, data: &[u8]) -> io::Result<()> {
    // Every qualifying run contains a whole half-run aligned from the start. A
    // nonzero word in each such interval rules out all holes without scanning dense data.
    if data.len() < MIN_HOLE
        || data
            .as_chunks::<{ MIN_HOLE / 2 }>()
            .0
            .iter()
            .all(|interval| interval[..8] != [0; 8])
    {
        return file.write_all(data);
    }
    let mut holes = zero_extents(data).peekable();
    let prefix_end = holes.peek().map_or(data.len(), |hole| hole.start);
    file.write_all(&data[..prefix_end])?;
    while let Some(hole) = holes.next() {
        let end = u64::try_from(hole.end).map_err(io::Error::other)?;
        if hole.end == data.len() {
            // Some filesystems support ordinary writes but cannot extend a file with ftruncate.
            if let Err(err) = file.set_len(end) {
                if !matches!(
                    err.kind(),
                    io::ErrorKind::Unsupported | io::ErrorKind::PermissionDenied
                ) {
                    return Err(err);
                }
                file.write_all(&data[hole.clone()])?;
            }
        } else {
            file.seek(SeekFrom::Start(end))?;
            let next = holes.peek().map_or(data.len(), |hole| hole.start);
            file.write_all(&data[hole.end..next])?;
        }
        // APFS can physically allocate a skipped extent when a write extends past it.
        #[cfg(target_vendor = "apple")]
        if hole.end < data.len() {
            deallocate_zero_pages(file, hole)?;
        }
    }
    Ok(())
}

/// APFS can reclaim whole physical blocks. On volumes without hole punching the
/// skipped extents already contain the correct bytes.
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
fn deallocate_zero_pages(file: &File, hole: Range<usize>) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;

    let start = hole.start.next_multiple_of(PAGE);
    let end = hole.end / PAGE * PAGE;
    let range = libc::fpunchhole_t {
        fp_flags: 0,
        reserved: 0,
        fp_offset: i64::try_from(start).map_err(io::Error::other)?,
        fp_length: i64::try_from(end - start).map_err(io::Error::other)?,
    };
    // SAFETY: fcntl borrows the open regular file and the initialized request for this call.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PUNCHHOLE, &raw const range) } == -1 {
        let err = io::Error::last_os_error();
        if !matches!(
            err.raw_os_error(),
            Some(
                libc::ENOTSUP
                    | libc::EOPNOTSUPP
                    | libc::ENOSYS
                    | libc::ENOTTY
                    | libc::EINVAL
                    | libc::EPERM
                    | libc::EACCES
            )
        ) {
            return Err(err);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read as _, os::unix::fs::MetadataExt as _};

    #[test]
    fn sparse_writer_reclaims_supported_interior_extents() {
        let mut bytes = vec![0xA5; 4 * MIN_HOLE];
        let hole = MIN_HOLE..3 * MIN_HOLE;
        bytes[hole.clone()].fill(0);
        let mut dense = tempfile::tempfile().unwrap();
        dense.write_all(&bytes).unwrap();
        dense.sync_all().unwrap();
        let dense_blocks = dense.metadata().unwrap().blocks();

        // Probe the same filesystem. It may reserve physical blocks for an interior gap.
        let mut probe = tempfile::tempfile().unwrap();
        probe.write_all(&bytes[..hole.start]).unwrap();
        probe.seek(SeekFrom::Start(hole.end as u64)).unwrap();
        probe.write_all(&bytes[hole.end..]).unwrap();
        #[cfg(target_vendor = "apple")]
        deallocate_zero_pages(&probe, hole).unwrap();
        probe.sync_all().unwrap();

        let mut staged = tempfile::tempfile().unwrap();
        write_staged_chunk_bytes(&mut staged, &bytes).unwrap();
        staged.sync_all().unwrap();
        if probe.metadata().unwrap().blocks() < dense_blocks {
            assert!(staged.metadata().unwrap().blocks() < dense_blocks);
        }
        staged.rewind().unwrap();
        let mut recovered = Vec::new();
        staged.read_to_end(&mut recovered).unwrap();
        assert_eq!(recovered, bytes);
    }

    #[test]
    fn sparse_chunk_preserves_interior_holes_short_runs_and_an_unaligned_tail() {
        let mut bytes = vec![0u8; 8 * MIN_HOLE + 3];
        // A three-byte prefix aligns subsequent pages from EOF.
        bytes[..3].fill(0x11);
        bytes[3 + 2 * MIN_HOLE..3 + 3 * MIN_HOLE].fill(0x22);
        bytes[3 + 4 * MIN_HOLE - PAGE..3 + 6 * MIN_HOLE].fill(0x33);
        assert_eq!(
            zero_extents(&bytes).collect::<Vec<_>>(),
            [3..3 + 2 * MIN_HOLE, 3 + 6 * MIN_HOLE..bytes.len()]
        );
        let mut staged = tempfile::tempfile().unwrap();
        write_staged_chunk_bytes(&mut staged, &bytes).unwrap();
        staged.sync_all().unwrap();
        staged.rewind().unwrap();
        let mut recovered = Vec::new();
        staged.read_to_end(&mut recovered).unwrap();
        assert_eq!(recovered, bytes);
    }
}
