//! Copy a checkpoint artifact from its already bound descriptor into a new private file.

use std::{fs::File, io, path::Path};

/// Clone the data extents where supported. Both paths create a distinct, exclusive
/// destination. The caller authenticates and syncs that destination before publication.
pub(super) fn copy(
    source: &File,
    destination: &Path,
    stream: impl FnOnce(&File, &mut File) -> io::Result<()>,
) -> io::Result<File> {
    #[cfg(target_vendor = "apple")]
    if plain_private_file(source)? {
        use rustix::{
            fs::{CWD, CloneFlags, Mode, OFlags, fclonefileat, open},
            io::Errno,
        };

        // NOOWNERCOPY selects the new file's ordinary owner/group. Without
        // CLONE_ACL the new file inherits the destination directory's ACL.
        match fclonefileat(source, CWD, destination, CloneFlags::NOOWNERCOPY) {
            Ok(()) => {
                let copy = File::from(open(
                    destination,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
                    Mode::empty(),
                )?);
                if !plain_private_file(&copy)? {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "cloned checkpoint metadata changed",
                    ));
                }
                return Ok(copy);
            }
            Err(Errno::NOTSUP | Errno::XDEV | Errno::NOSYS | Errno::PERM | Errno::ACCESS) => {}
            Err(error) => return Err(error.into()),
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut output = options.open(destination)?;
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(target_arch = "sparc", target_arch = "sparc64"))
    ))]
    {
        use rustix::{fs::ioctl_ficlone, io::Errno};
        match ioctl_ficlone(&output, source) {
            Ok(()) => return Ok(output),
            // Linux filesystems report unsupported reflinks with several errors.
            Err(
                Errno::OPNOTSUPP
                | Errno::NOTTY
                | Errno::INVAL
                | Errno::PERM
                | Errno::ACCESS
                | Errno::BADF
                | Errno::XDEV
                | Errno::NOSYS,
            ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    stream(source, &mut output)?;
    Ok(output)
}

/// Apple clones copy the mode, flags and extended attributes along with the data.
/// Use ordinary creation for sources bearing custom metadata (including resource forks).
#[cfg(target_vendor = "apple")]
fn plain_private_file(source: &File) -> io::Result<bool> {
    let metadata = rustix::fs::fstat(source)?;
    if metadata.st_mode & 0o7777 != 0o600 || metadata.st_flags != 0 {
        return Ok(false);
    }
    let mut names = [0; 64];
    match rustix::fs::flistxattr(source, &mut names[..]) {
        Ok(n) => Ok(n == 0 || &names[..n] == b"com.apple.provenance\0"),
        Err(
            rustix::io::Errno::RANGE
            | rustix::io::Errno::NOTSUP
            | rustix::io::Errno::ACCESS
            | rustix::io::Errno::PERM,
        ) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn checkpoint_copies_are_independent_and_exclusive() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        let destination = directory.path().join("copy");
        let bytes = [0xab; 16 * 1024 + 3];
        // NamedTempFile creates the same private source mode as the generation writer.
        let mut original = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
        original.write_all(&bytes).unwrap();
        original.persist(&source).unwrap();
        let input = File::open(&source).unwrap();
        let output = copy(&input, &destination, |mut input, output| {
            io::copy(&mut input, output).map(|_| ())
        })
        .unwrap();
        output.sync_all().unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), bytes);
        assert_eq!(
            copy(&input, &destination, |_, _| unreachable!())
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        std::fs::write(&source, b"source changed").unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), bytes);
        std::fs::write(&destination, b"copy changed").unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), b"source changed");
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn apple_streams_custom_metadata_as_plain_data() {
        let directory = tempfile::tempdir().unwrap();
        let mut source = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
        source.write_all(b"source").unwrap();
        match rustix::fs::fsetxattr(
            source.as_file(),
            "test.checkpoint",
            b"custom",
            rustix::fs::XattrFlags::empty(),
        ) {
            Ok(()) => {}
            Err(rustix::io::Errno::NOTSUP) => return,
            Err(error) => panic!("set test attribute: {error}"),
        }
        assert!(!plain_private_file(source.as_file()).unwrap());
        let destination = directory.path().join("copy");
        let mut streamed = false;
        copy(
            &File::open(source.path()).unwrap(),
            &destination,
            |mut input, output| {
                streamed = true;
                io::copy(&mut input, output).map(|_| ())
            },
        )
        .unwrap();
        assert!(streamed);
        assert_eq!(std::fs::read(&destination).unwrap(), b"source");
        assert!(rustix::fs::getxattr(&destination, "test.checkpoint", &mut [0u8; 10][..]).is_err());
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn apple_streams_nonprivate_source_into_private_destination() {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        let destination = directory.path().join("copy");
        std::fs::write(&source, b"original").unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o644)).unwrap();
        let input = File::open(&source).unwrap();
        assert!(!plain_private_file(&input).unwrap());
        let mut streamed = false;
        let output = copy(&input, &destination, |mut input, output| {
            streamed = true;
            io::copy(&mut input, output).map(|_| ())
        })
        .unwrap();
        assert!(streamed);
        assert_eq!(
            output.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read(destination).unwrap(), b"original");
    }
}
