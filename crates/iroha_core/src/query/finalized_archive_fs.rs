//! Filesystem primitives shared by the finalized provider-ingest and reputation archives.
//!
//! Both archives stage immutable records under exclusive temporary names and publish canonical
//! digest names without replacement. Unix uses descriptor-relative hard links; Windows uses
//! retained-handle rename with explicit pending phases. Every original is revalidated.

#[cfg(unix)]
use std::{
    ffi::{OsStr, OsString},
    fs, io,
};

#[cfg(windows)]
pub(super) mod windows;

/// Give even malformed test frames the same file custody as a published record.
/// A private-file refusal must never stand in for the intended decoder failure.
#[cfg(test)]
pub(super) fn create_test_artifact(path: &std::path::Path, bytes: &[u8]) {
    use std::io::Write as _;

    let mut original = iroha_fs::RetainedFile::create_new_private(path).unwrap();
    original.file_mut().write_all(bytes).unwrap();
    let original = original.seal().unwrap();
    iroha_fs::FileSnapshot::private_journal(original.file()).unwrap();
}

/// Prefix of exclusive staged artifacts awaiting publication under their canonical name.
pub(super) const STAGED_FILE_PREFIX: &str = ".staged-";

pub(super) fn bounded_bytes_len(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}
pub(super) fn is_canonical_digest_file_name(name: &str, suffix: &str) -> bool {
    let Some(stem) = name.strip_suffix(suffix) else {
        return false;
    };
    stem.len() == 64
        && stem
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
pub(super) fn canonical_bytes_domain_digest(domain: &[u8], bytes: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain);
    hasher.update(bytes);
    *hasher.finalize().as_bytes()
}
#[cfg(unix)]
pub(super) fn create_unix_staged_file(directory: &fs::File) -> io::Result<(fs::File, OsString)> {
    use std::os::unix::fs::MetadataExt as _;
    for _ in 0..128 {
        let name = OsString::from(format!(
            "{STAGED_FILE_PREFIX}{:08x}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let file = match rustix::fs::openat(
            directory,
            &name,
            rustix::fs::OFlags::WRONLY
                | rustix::fs::OFlags::CREATE
                | rustix::fs::OFlags::EXCL
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        ) {
            Ok(file) => fs::File::from(file),
            Err(rustix::io::Errno::EXIST) => continue,
            Err(error) => return Err(io::Error::from(error)),
        };
        let metadata = file.metadata()?;
        let entry = rustix::fs::statat(directory, &name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
            .map_err(io::Error::from)?;
        if !metadata.is_file()
            || metadata.nlink() != 1
            || !unix_stat_matches_metadata(&entry, &metadata, 1)
        {
            let _ = rustix::fs::unlinkat(directory, &name, rustix::fs::AtFlags::empty());
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "exclusive staged artifact identity changed during creation",
            ));
        }
        return Ok((file, name));
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a unique staged archive artifact",
    ))
}
#[cfg(unix)]
pub(super) fn unix_staged_file_has_canonical_target(
    directory: &fs::File,
    staged_name: &OsStr,
    staged: &rustix::fs::Stat,
    canonical_suffix: &str,
) -> Result<bool, rustix::io::Errno> {
    use std::os::unix::ffi::OsStrExt as _;
    let entries = rustix::fs::Dir::read_from(directory)?;
    let mut matches = 0_u8;
    for entry in entries {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name == OsStr::new(".") || name == OsStr::new("..") || name == staged_name {
            continue;
        }
        let Some(name_utf8) = name.to_str() else {
            continue;
        };
        if !is_canonical_digest_file_name(name_utf8, canonical_suffix) {
            continue;
        }
        let candidate = rustix::fs::statat(directory, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)?;
        if candidate.st_dev == staged.st_dev && candidate.st_ino == staged.st_ino {
            if rustix::fs::FileType::from_raw_mode(candidate.st_mode)
                != rustix::fs::FileType::RegularFile
                || u64::from(candidate.st_nlink) != 2
                || candidate.st_size != staged.st_size
            {
                return Ok(false);
            }
            matches = matches.saturating_add(1);
        }
    }
    Ok(matches == 1)
}
#[cfg(unix)]
pub(super) fn unix_stat_matches_metadata(
    entry: &rustix::fs::Stat,
    metadata: &fs::Metadata,
    expected_links: u64,
) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    rustix::fs::FileType::from_raw_mode(entry.st_mode) == rustix::fs::FileType::RegularFile
        && crate::kura::unix_device_identity(entry.st_dev) == metadata.dev()
        && entry.st_ino == metadata.ino()
        && u64::from(entry.st_nlink) == expected_links
        && metadata.nlink() == expected_links
        && u64::try_from(entry.st_size).ok() == Some(metadata.len())
}

#[cfg(unix)]
pub(super) fn archive_file_metadata_unchanged(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.nlink() == 1
        && right.nlink() == 1
        && left.len() == right.len()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

#[cfg(unix)]
pub(super) fn verify_unix_named_file(
    directory: &fs::File,
    name: &OsStr,
    metadata: &fs::Metadata,
    expected_len: u64,
) -> io::Result<()> {
    let entry = rustix::fs::statat(directory, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
        .map_err(io::Error::from)?;
    if !metadata.is_file()
        || metadata.len() != expected_len
        || !unix_stat_matches_metadata(&entry, metadata, 1)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "descriptor-relative archive artifact identity mismatch",
        ));
    }
    Ok(())
}

/// Recheck a published artifact without retaining a second copy of the canonical bytes.
/// A newly linked target must still be the staged inode. An existing target must match
/// exactly, but by construction it has a different inode from this attempt's stage.
#[cfg(unix)]
pub(super) fn published_file_matches(
    directory: &fs::File,
    name: &OsStr,
    expected: &[u8],
    staged: Option<&fs::Metadata>,
) -> io::Result<bool> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};

    let before = statat(directory, name, AtFlags::SYMLINK_NOFOLLOW).map_err(io::Error::from)?;
    let expected_len = bounded_bytes_len(expected);
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile
        || u64::from(before.st_nlink) != 1
        || u64::try_from(before.st_size)
            .ok()
            .is_none_or(|size| size > expected_len)
        || staged.is_some_and(|original| !unix_stat_matches_metadata(&before, original, 1))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "published archive artifact is not the expected bounded direct file",
        ));
    }
    // Never wait on a special file substituted between statat and openat.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut file =
        fs::File::from(openat(directory, name, flags, Mode::empty()).map_err(io::Error::from)?);
    let opened = file.metadata()?;
    if !unix_stat_matches_metadata(&before, &opened, 1) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "published archive artifact changed while opening",
        ));
    }
    verify_unix_named_file(directory, name, &opened, opened.len())?;
    let matches = opened.len() == expected_len && stream_matches(&mut file, expected)?;
    let after = file.metadata()?;
    if !archive_file_metadata_unchanged(&opened, &after) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "published archive artifact changed while reading",
        ));
    }
    verify_unix_named_file(directory, name, &after, opened.len())?;
    Ok(matches)
}

#[cfg(unix)]
fn stream_matches(reader: &mut impl io::Read, expected: &[u8]) -> io::Result<bool> {
    let mut scratch = [0_u8; 16 * 1024];
    for chunk in expected.chunks(scratch.len()) {
        let buffer = &mut scratch[..chunk.len()];
        reader.read_exact(buffer)?;
        if buffer != chunk {
            return Ok(false);
        }
    }
    // Probe EOF separately so a growing file cannot expand the read buffer.
    match reader.read_exact(&mut scratch[..1]) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(true),
        Err(error) => Err(error),
        Ok(()) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "published archive artifact grew while reading",
        )),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn publication_comparison_is_bounded_and_checks_the_final_byte() {
        let bytes = vec![0x45; 1024 * 1024 + 1];
        assert!(stream_matches(&mut bytes.as_slice(), &bytes).unwrap());
        assert!(stream_matches(&mut &b""[..], b"").unwrap());
        let mut actual = bytes.clone();
        *actual.last_mut().unwrap() ^= 1;
        assert!(!stream_matches(&mut actual.as_slice(), &bytes).unwrap());
        actual[0] ^= 1;
        let mut cursor = io::Cursor::new(&actual);
        assert!(!stream_matches(&mut cursor, &bytes).unwrap());
        assert!(cursor.position() <= 16 * 1024);
        assert!(stream_matches(&mut &bytes[..bytes.len() - 1], &bytes).is_err());
        let mut growing = io::Cursor::new(&bytes);
        assert!(stream_matches(&mut growing, &bytes[..1]).is_err());
        assert_eq!(growing.position(), 2);
    }

    #[test]
    fn publication_binds_the_staged_inode_and_requires_a_direct_single_link() {
        let root = tempfile::tempdir().unwrap();
        let directory = fs::File::open(root.path()).unwrap();
        let name = OsStr::new("target");
        let target = root.path().join(name);
        let bytes = b"published bytes";
        fs::write(&target, bytes).unwrap();
        let original = fs::metadata(&target).unwrap();
        let check = |staged| published_file_matches(&directory, name, bytes, staged);
        assert!(check(Some(&original)).unwrap());
        assert!(verify_unix_named_file(&directory, name, &original, 0).is_err());
        assert!(!published_file_matches(&directory, name, b"published bytes!", None).unwrap());
        assert!(published_file_matches(&directory, name, b"short", None).is_err());

        let displaced = root.path().join("displaced");
        fs::rename(&target, &displaced).unwrap();
        fs::write(&target, bytes).unwrap();
        assert!(!archive_file_metadata_unchanged(
            &original,
            &fs::metadata(&target).unwrap()
        ));
        assert!(check(Some(&original)).is_err());
        assert!(check(None).unwrap(), "existing target with identical bytes");
        fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(&displaced, &target).unwrap();
        assert!(check(None).is_err());
        fs::remove_file(&target).unwrap();
        fs::hard_link(&displaced, &target).unwrap();
        assert!(check(None).is_err());
    }
}
