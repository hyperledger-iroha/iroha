//! Files that only the controller may write, and bounded reads.

use std::{
    ffi::OsStr,
    fs, io,
    io::{Read, Write as _},
    os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _},
    path::Path,
};

use zeroize::Zeroizing;

use crate::controller::error::{ControllerError, invalid, refused};

/// Read up to the end of the input, which may have at most `max_bytes`.
///
/// The memory is reserved once and wiped afterwards, so no copy of a secret stays behind.
pub(crate) fn read_bounded(
    reader: impl Read,
    max_bytes: usize,
    label: &str,
) -> Result<Zeroizing<Vec<u8>>, ControllerError> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(max_bytes + 1));
    reader.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return invalid(format!("{label} exceeds the limit of {max_bytes} bytes"));
    }
    Ok(bytes)
}

/// Read a file that belongs to this process's user and that nobody else can write or read. The
/// result is `None` when it does not exist.
///
/// The file is opened once and all checks apply to the open file. A writer that replaces the file
/// at the same time does not disturb the reader, who sees either the old or the new content.
pub(crate) fn read_private_file(
    path: &Path,
    max_bytes: usize,
    label: &str,
) -> Result<Option<Zeroizing<Vec<u8>>>, ControllerError> {
    let file = match fs::OpenOptions::new()
        .read(true)
        // `O_NONBLOCK` keeps a named pipe from blocking the open.
        .custom_flags(nix::libc::O_CLOEXEC | nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return refused(format!("cannot open {label} {}: {error}", path.display())),
    };
    let before = file.metadata()?;
    check_private_file(&before, path, label)?;
    let bytes = read_bounded(&file, max_bytes, label)?;
    let after = file.metadata()?;
    let version =
        |metadata: &fs::Metadata| (metadata.len(), metadata.mtime(), metadata.mtime_nsec());
    if version(&before) != version(&after) || after.len() != bytes.len() as u64 {
        return refused(format!(
            "{label} {} changed while it was read",
            path.display()
        ));
    }
    Ok(Some(bytes))
}

/// Refuse a file that somebody else could have written, or could write or read now.
pub(crate) fn check_private_file(
    metadata: &fs::Metadata,
    path: &Path,
    label: &str,
) -> Result<(), ControllerError> {
    let problem = if !metadata.is_file() {
        "is not a regular file"
    } else if metadata.uid() != effective_uid() {
        "belongs to another user"
    } else if metadata.mode() & 0o7777 & !0o600 != 0 {
        "must have mode 0600 or 0400"
    } else if metadata.nlink() > 1 {
        // An open file that was just replaced has no link.
        "has more than one name"
    } else {
        return Ok(());
    };
    refused(format!("{label} {} {problem}", path.display()))
}

/// Replace a private file. A reader sees the old or the new content, also when this process is
/// killed at any moment.
///
/// The content does not reach a disk before this function returns. The directory of the controller
/// is in memory anyway and has the lifetime of the routes that the file describes.
pub(crate) fn write_private_file(
    path: &Path,
    bytes: &[u8],
    label: &str,
) -> Result<(), ControllerError> {
    let (Some(directory), Some(name)) = (path.parent(), path.file_name().and_then(OsStr::to_str))
    else {
        return refused(format!("{label} path {} is invalid", path.display()));
    };
    check_directory(directory)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) => check_private_file(&metadata, path, label)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let temporary = directory.join(format!(".{name}.{}.tmp", std::process::id()));
    // An earlier process with the same number may have been killed here.
    match fs::remove_file(&temporary) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(nix::libc::O_CLOEXEC | nix::libc::O_NOFOLLOW)
        .open(&temporary)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| fs::rename(&temporary, path));
    if let Err(error) = written {
        // The first error is the one that explains the problem.
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

/// Create the directory of the controller if it is missing, and check that nobody else can reach
/// into it.
pub(crate) fn ensure_private_directory(directory: &Path) -> Result<(), ControllerError> {
    if let Some(parent) = directory.parent() {
        check_directory(parent)?;
    }
    match fs::DirBuilder::new().mode(0o700).create(directory) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error.into()),
        _ => {}
    }
    check_private_directory(directory)
}

/// Check the directory of the controller.
pub(crate) fn check_private_directory(directory: &Path) -> Result<(), ControllerError> {
    let metadata = fs::symlink_metadata(directory)?;
    if !metadata.is_dir() || metadata.uid() != effective_uid() || metadata.mode() & 0o7777 != 0o700
    {
        return refused(format!(
            "{} must be a directory of this user with mode 0700",
            directory.display()
        ));
    }
    check_directory(directory)
}

/// Check that no other user can replace anything on the path to this directory.
pub(crate) fn check_directory(directory: &Path) -> Result<(), ControllerError> {
    if !directory.is_absolute() {
        return refused(format!("{} must be absolute", directory.display()));
    }
    for ancestor in directory.canonicalize()?.ancestors() {
        let metadata = fs::symlink_metadata(ancestor)?;
        let owner = metadata.uid();
        let writable_by_others = metadata.mode() & 0o022 != 0;
        // In a sticky directory of root, such as `/tmp`, nobody can replace another user's entry.
        let sticky = owner == 0 && metadata.mode() & 0o1000 != 0;
        if !metadata.is_dir()
            || (owner != 0 && owner != effective_uid())
            || (writable_by_others && !sticky)
        {
            return refused(format!(
                "another user can change the directory {}",
                ancestor.display()
            ));
        }
    }
    Ok(())
}

pub(crate) fn effective_uid() -> u32 {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    unsafe { nix::libc::geteuid() }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;
    use crate::controller::test_dir::TestDir;

    const LABEL: &str = "test file";

    #[test]
    fn input_is_read_up_to_its_limit_without_growing_the_buffer() {
        let input = vec![7_u8; 100];
        let bytes = read_bounded(input.as_slice(), 100, LABEL).expect("exact limit");
        assert_eq!(*bytes, input);
        assert_eq!(bytes.capacity(), 101, "a second buffer would keep a copy");
        assert!(matches!(
            read_bounded(input.as_slice(), 99, LABEL),
            Err(ControllerError::InvalidPayload(_))
        ));
        assert!(
            read_bounded(io::empty(), 0, LABEL)
                .expect("empty")
                .is_empty()
        );
    }

    #[test]
    fn a_private_file_is_replaced_as_a_whole() {
        let dir = TestDir::new();
        let path = dir.path().join("state");
        assert!(
            read_private_file(&path, 16, LABEL)
                .expect("missing file")
                .is_none()
        );
        // A process with this number was killed before it could rename its file.
        let left_behind = dir
            .path()
            .join(format!(".state.{}.tmp", std::process::id()));
        fs::write(&left_behind, b"half").expect("temporary file");
        for content in [&b"first"[..], b"second one", b""] {
            write_private_file(&path, content, LABEL).expect("write");
            let read = read_private_file(&path, 16, LABEL).expect("read");
            assert_eq!(read.expect("file").as_slice(), content);
        }
        assert!(!left_behind.exists());
        assert_eq!(
            fs::symlink_metadata(&path).expect("metadata").mode() & 0o7777,
            0o600
        );
        write_private_file(&path, &[0; 17], LABEL).expect("write");
        assert!(read_private_file(&path, 16, LABEL).is_err(), "too large");
    }

    /// `status` reads without a lock while the supervisor replaces the file every second.
    #[test]
    fn reading_during_a_replacement_never_fails() {
        let dir = TestDir::new();
        let path = dir.path().join("state");
        write_private_file(&path, &[0; 4096], LABEL).expect("write");
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                let mut value = 0_u8;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    value = value.wrapping_add(1);
                    write_private_file(&path, &[value; 4096], LABEL).expect("write");
                }
            });
            let results: Vec<_> = (0..2_000)
                .map(|_| read_private_file(&path, 8192, LABEL))
                .collect();
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            writer.join().expect("writer");
            for result in results {
                let bytes = result.expect("read").expect("file");
                assert_eq!(bytes.len(), 4096);
                assert!(bytes.iter().all(|byte| *byte == bytes[0]), "mixed content");
            }
        });
    }

    #[test]
    fn files_that_others_can_change_are_refused() {
        let dir = TestDir::new();
        let path = dir.path().join("state");
        let refused = |reason: &str| {
            assert!(read_private_file(&path, 16, LABEL).is_err(), "{reason}");
            assert!(
                write_private_file(&path, b"new", LABEL).is_err(),
                "{reason}"
            );
        };

        write_private_file(&path, b"content", LABEL).expect("write");
        for mode in [0o640, 0o604, 0o620, 0o700, 0o4600] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("mode");
            refused("mode");
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("mode");

        let second_name = dir.path().join("second");
        fs::hard_link(&path, &second_name).expect("link");
        refused("two names");
        fs::remove_file(&path).expect("remove");

        symlink(&second_name, &path).expect("symlink");
        refused("symbolic link");
        fs::remove_file(&path).expect("remove");

        fs::create_dir(&path).expect("directory");
        refused("directory");
    }

    #[test]
    fn a_named_pipe_does_not_block_the_reader() {
        let dir = TestDir::new();
        let path = dir.path().join("state");
        let name = std::ffi::CString::new(path.to_str().expect("path")).expect("name");
        // SAFETY: `name` is a valid string for the duration of the call.
        assert_eq!(unsafe { nix::libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(read_private_file(&path, 16, LABEL).is_err());
    }

    #[test]
    fn the_directory_must_be_out_of_reach_for_others() {
        let dir = TestDir::new();
        let directory = dir.path().join("controller");
        for _ in 0..2 {
            ensure_private_directory(&directory).expect("directory");
        }
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).expect("mode");
        assert!(ensure_private_directory(&directory).is_err());
        fs::remove_dir(&directory).expect("remove");
        symlink(dir.path(), &directory).expect("symlink");
        assert!(ensure_private_directory(&directory).is_err());
        fs::remove_file(&directory).expect("remove");

        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o777)).expect("mode");
        assert!(ensure_private_directory(&directory).is_err());
        assert!(check_directory(Path::new("relative")).is_err());
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).expect("mode");
    }
}
