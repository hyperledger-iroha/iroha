//! Shared fail-closed filesystem primitives for finalized projection archives.

use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

#[cfg(unix)]
use std::{ffi::OsString, io::Write as _};

/// Prefix reserved for unpublished immutable archive artifacts.
pub(super) const STAGED_FILE_PREFIX: &str = ".staged-";

/// Stable diagnostics and bounded-allocation policy for one archive family.
#[derive(Debug)]
pub(super) struct ArchiveFsProfile {
    allowed_root: &'static [&'static str],
    unknown_root: &'static str,
    unsafe_stage: &'static str,
    staged_changed: &'static str,
    staged_unbound: Option<&'static str>,
    published_link_mismatch: &'static str,
    immutable_target_mismatch: &'static str,
    writer_lock: &'static str,
    directory_identity: &'static str,
    named_file_identity: &'static str,
    unix_bounded_file: &'static str,
    unix_open_changed: &'static str,
    unix_read_changed: &'static str,
    direct_file: &'static str,
    direct_open_changed: &'static str,
    direct_read_changed: &'static str,
    unlink_invalid: &'static str,
    #[cfg(not(unix))]
    unlink_operation: &'static str,
    open_before_unlink: bool,
    #[cfg(not(unix))]
    reject_non_utf8_stage: bool,
    fallible_reservation: bool,
    possessive_rollback: bool,
}

/// Provider-ingest archive filesystem behavior and legacy diagnostics.
pub(super) static PROVIDER_INGEST_PROFILE: ArchiveFsProfile = ArchiveFsProfile {
    allowed_root: &["records", "checkpoints", ".writer.lock"],
    unknown_root: "unknown object in finalized provider-ingest archive root",
    unsafe_stage: "staged artifact is neither private nor linked to one canonical target",
    staged_changed: "staged artifact changed before immutable publication",
    staged_unbound: None,
    published_link_mismatch: "published link differs from staged artifact",
    immutable_target_mismatch: "immutable target already contains different bytes",
    writer_lock: "writer lock must be a direct single-link regular file",
    directory_identity: "archive directory must be direct and have a stable identity",
    named_file_identity: "descriptor-relative artifact identity mismatch",
    unix_bounded_file: "artifact is not a bounded direct single-link regular file",
    unix_open_changed: "artifact changed while opening",
    unix_read_changed: "artifact changed while reading",
    direct_file: "artifact must be a bounded direct single-link regular file",
    direct_open_changed: "artifact identity changed while opening",
    direct_read_changed: "artifact changed while reading",
    unlink_invalid: "immutable archive artifact changed before retention unlink",
    #[cfg(not(unix))]
    unlink_operation: "descriptor-relative immutable prefix cleanup",
    open_before_unlink: true,
    #[cfg(not(unix))]
    reject_non_utf8_stage: false,
    fallible_reservation: true,
    possessive_rollback: false,
};

/// Reputation archive filesystem behavior and legacy diagnostics.
pub(super) static REPUTATION_PROFILE: ArchiveFsProfile = ArchiveFsProfile {
    allowed_root: &["anchors", "checkpoints", "policies", ".writer.lock"],
    unknown_root: "unknown object in finalized reputation archive root",
    unsafe_stage: "staged archive artifact is neither private nor linked to one canonical target",
    staged_changed: "staged archive artifact changed before immutable publication",
    staged_unbound: Some("staged archive artifact could not be bound before immutable publication"),
    published_link_mismatch: "published archive link does not identify the staged artifact",
    immutable_target_mismatch: "immutable archive target already contains different bytes",
    writer_lock: "archive writer lock must be a direct single-link regular file",
    directory_identity: "archive directory must be direct and have a stable filesystem identity",
    named_file_identity: "descriptor-relative archive artifact identity mismatch",
    unix_bounded_file: "descriptor-relative archive artifact is not a bounded direct regular file",
    unix_open_changed: "descriptor-relative archive artifact changed while opening",
    unix_read_changed: "descriptor-relative archive artifact changed while reading",
    direct_file: "archive artifact must be a bounded direct single-link regular file",
    direct_open_changed: "archive artifact identity changed while opening",
    direct_read_changed: "archive artifact changed while reading",
    unlink_invalid: "compaction target is not a single-link direct regular file",
    #[cfg(not(unix))]
    unlink_operation: "descriptor-relative immutable artifact unlink",
    open_before_unlink: false,
    #[cfg(not(unix))]
    reject_non_utf8_stage: true,
    fallible_reservation: false,
    possessive_rollback: true,
};

impl ArchiveFsProfile {
    fn staged_publication_reason(&self, source: &io::Error) -> &'static str {
        self.staged_unbound
            .filter(|_| source.kind() != io::ErrorKind::InvalidData)
            .unwrap_or(self.staged_changed)
    }

    fn staged_rollback_error(
        &self,
        unlink_error: rustix::io::Errno,
        rollback_error: rustix::io::Errno,
    ) -> io::Error {
        let possessive = if self.possessive_rollback { "its " } else { "" };
        io::Error::other(format!(
            "failed to remove staged artifact ({unlink_error}) and roll back {possessive}published link ({rollback_error})"
        ))
    }
}

/// Internal filesystem failure mapped into each archive's public error type.
#[derive(Debug)]
pub(super) enum ArchiveFsError {
    /// An unsafe namespace object or storage transition was observed.
    InvalidStorage {
        /// Unsafe path.
        path: PathBuf,
        /// Stable validation failure.
        reason: &'static str,
    },
    /// A required handle-relative operation is unavailable.
    #[cfg(not(unix))]
    UnsupportedPlatform {
        /// Unsupported operation.
        operation: &'static str,
        /// Compile-target operating system.
        platform: &'static str,
    },
    /// A bounded, no-follow read failed.
    Read {
        /// Artifact path.
        path: PathBuf,
        /// Source I/O error.
        source: io::Error,
    },
    /// An immutable publication or unlink failed.
    Write {
        /// Artifact path.
        path: PathBuf,
        /// Source I/O error.
        source: io::Error,
    },
    /// A namespace durability barrier failed.
    NamespaceSync {
        /// Directory path.
        path: PathBuf,
        /// Source I/O error.
        source: io::Error,
    },
    /// The exclusive writer lock could not be acquired.
    WriterBusy {
        /// Writer-lock path.
        path: PathBuf,
        /// Source lock error.
        source: io::Error,
    },
    /// An immutable target escaped its bound directory.
    PathBindingMismatch {
        /// Misbound path.
        path: PathBuf,
    },
}

/// Platform-stable identity of one opened archive object.
#[cfg(unix)]
pub(super) type ArchiveFileIdentity = (u64, u64);
/// Platform-stable identity of one opened archive object.
#[cfg(windows)]
pub(super) type ArchiveFileIdentity = (Option<u32>, Option<u64>);
/// Unavailable archive identity on unsupported platforms.
#[cfg(not(any(unix, windows)))]
pub(super) type ArchiveFileIdentity = ();

/// Return a saturating byte length suitable for bounded accounting.
pub(super) fn bounded_bytes_len(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}

/// Validate one lowercase hex digest filename with the supplied suffix.
pub(super) fn is_canonical_digest_file_name(name: &str, suffix: &str) -> bool {
    let Some(stem) = name.strip_suffix(suffix) else {
        return false;
    };
    stem.len() == 64
        && stem
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Validate an absolute, normalized, non-root archive path.
pub(super) fn validate_archive_root_path(path: &Path) -> Result<(), ArchiveFsError> {
    if !path.is_absolute()
        || path.parent().is_none()
        || path
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
    {
        return Err(ArchiveFsError::InvalidStorage {
            path: path.to_path_buf(),
            reason: "archive root must be an absolute normalized non-root path",
        });
    }
    Ok(())
}

/// Reject symlinks and non-directories in the existing part of a path.
pub(super) fn verify_existing_directory_ancestry(path: &Path) -> Result<(), ArchiveFsError> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(ArchiveFsError::InvalidStorage {
                    path: current,
                    reason: "archive ancestry contains a symlink or non-directory component",
                });
            }
            Ok(_) => {}
            Err(source) if source.kind() == io::ErrorKind::NotFound => break,
            Err(source) => {
                return Err(ArchiveFsError::Read {
                    path: current,
                    source,
                });
            }
        }
    }
    Ok(())
}

/// Verify every component in an existing absolute directory path.
pub(super) fn verify_absolute_directory_ancestry(path: &Path) -> Result<(), ArchiveFsError> {
    validate_archive_root_path(path)?;
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        let metadata = fs::symlink_metadata(&current).map_err(|source| ArchiveFsError::Read {
            path: current.clone(),
            source,
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(ArchiveFsError::InvalidStorage {
                path: current,
                reason: "archive ancestry contains a symlink or non-directory component",
            });
        }
    }
    #[cfg(unix)]
    open_unix_directory_ancestry(path).map(drop)?;
    Ok(())
}

/// Open an absolute directory by walking it with no-follow descriptors.
#[cfg(unix)]
pub(super) fn open_unix_directory_ancestry(path: &Path) -> Result<fs::File, ArchiveFsError> {
    use std::os::unix::fs::MetadataExt as _;

    let mut current = fs::File::from(
        rustix::fs::open(
            "/",
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(io::Error::from)
        .map_err(|source| ArchiveFsError::Read {
            path: PathBuf::from("/"),
            source,
        })?,
    );
    for component in path.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        let before = rustix::fs::statat(&current, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
            .map_err(io::Error::from)
            .map_err(|source| ArchiveFsError::Read {
                path: path.to_path_buf(),
                source,
            })?;
        if rustix::fs::FileType::from_raw_mode(before.st_mode) != rustix::fs::FileType::Directory {
            return Err(ArchiveFsError::InvalidStorage {
                path: path.to_path_buf(),
                reason: "archive ancestry is not a direct directory chain",
            });
        }
        let child = fs::File::from(
            rustix::fs::openat(
                &current,
                name,
                rustix::fs::OFlags::RDONLY
                    | rustix::fs::OFlags::DIRECTORY
                    | rustix::fs::OFlags::NOFOLLOW
                    | rustix::fs::OFlags::CLOEXEC,
                rustix::fs::Mode::empty(),
            )
            .map_err(io::Error::from)
            .map_err(|source| ArchiveFsError::Read {
                path: path.to_path_buf(),
                source,
            })?,
        );
        let opened = child.metadata().map_err(|source| ArchiveFsError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let after = rustix::fs::statat(&current, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
            .map_err(io::Error::from)
            .map_err(|source| ArchiveFsError::Read {
                path: path.to_path_buf(),
                source,
            })?;
        if !opened.is_dir()
            || before.st_dev as u64 != opened.dev()
            || before.st_ino as u64 != opened.ino()
            || after.st_dev as u64 != opened.dev()
            || after.st_ino as u64 != opened.ino()
        {
            return Err(ArchiveFsError::InvalidStorage {
                path: path.to_path_buf(),
                reason: "archive ancestry changed during no-follow traversal",
            });
        }
        current = child;
    }
    Ok(current)
}

impl ArchiveFsProfile {
    /// Reject objects outside this archive's fixed root namespace.
    pub(super) fn validate_root_namespace(&self, root: &Path) -> Result<(), ArchiveFsError> {
        for entry in fs::read_dir(root).map_err(|source| ArchiveFsError::Read {
            path: root.to_path_buf(),
            source,
        })? {
            let entry = entry.map_err(|source| ArchiveFsError::Read {
                path: root.to_path_buf(),
                source,
            })?;
            if !self
                .allowed_root
                .iter()
                .any(|allowed| entry.file_name() == OsStr::new(allowed))
            {
                return Err(ArchiveFsError::InvalidStorage {
                    path: entry.path(),
                    reason: self.unknown_root,
                });
            }
        }
        Ok(())
    }

    /// Remove safe interrupted publication stages and reject hostile ones.
    pub(super) fn recover_staged_directory(
        &self,
        directory: &Path,
        expected_directory_identity: ArchiveFileIdentity,
        max_record_bytes: u64,
        canonical_suffix: &str,
    ) -> Result<(), ArchiveFsError> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt as _;

            let directory_file = open_unix_directory_ancestry(directory)?;
            verify_unix_directory_handle(&directory_file, expected_directory_identity, directory)?;
            let entries = rustix::fs::Dir::read_from(&directory_file)
                .map_err(io::Error::from)
                .map_err(|source| ArchiveFsError::Read {
                    path: directory.to_path_buf(),
                    source,
                })?;
            let mut removed = false;
            for entry in entries {
                let entry =
                    entry
                        .map_err(io::Error::from)
                        .map_err(|source| ArchiveFsError::Read {
                            path: directory.to_path_buf(),
                            source,
                        })?;
                let name = OsStr::from_bytes(entry.file_name().to_bytes());
                if name == OsStr::new(".") || name == OsStr::new("..") {
                    continue;
                }
                let Some(name_utf8) = name.to_str() else {
                    return Err(ArchiveFsError::InvalidStorage {
                        path: directory.join(name),
                        reason: "archive staged filename is not UTF-8",
                    });
                };
                if !name_utf8.starts_with(STAGED_FILE_PREFIX) {
                    continue;
                }
                let metadata = rustix::fs::statat(
                    &directory_file,
                    name,
                    rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
                )
                .map_err(io::Error::from)
                .map_err(|source| ArchiveFsError::Read {
                    path: directory.join(name),
                    source,
                })?;
                if rustix::fs::FileType::from_raw_mode(metadata.st_mode)
                    != rustix::fs::FileType::RegularFile
                    || u64::try_from(metadata.st_size)
                        .ok()
                        .is_none_or(|size| size > max_record_bytes)
                    || match metadata.st_nlink as u64 {
                        1 => false,
                        2 => !unix_staged_file_has_canonical_target(
                            &directory_file,
                            name,
                            &metadata,
                            canonical_suffix,
                        )
                        .map_err(io::Error::from)
                        .map_err(|source| ArchiveFsError::Read {
                            path: directory.join(name),
                            source,
                        })?,
                        _ => true,
                    }
                {
                    return Err(ArchiveFsError::InvalidStorage {
                        path: directory.join(name),
                        reason: self.unsafe_stage,
                    });
                }
                rustix::fs::unlinkat(&directory_file, name, rustix::fs::AtFlags::empty())
                    .map_err(io::Error::from)
                    .map_err(|source| ArchiveFsError::Write {
                        path: directory.join(name),
                        source,
                    })?;
                removed = true;
            }
            if removed {
                directory_file
                    .sync_all()
                    .map_err(|source| ArchiveFsError::NamespaceSync {
                        path: directory.to_path_buf(),
                        source,
                    })?;
            }
            return verify_unix_directory_handle(
                &directory_file,
                expected_directory_identity,
                directory,
            );
        }

        #[cfg(not(unix))]
        {
            let _ = (
                expected_directory_identity,
                canonical_suffix,
                max_record_bytes,
            );
            for entry in fs::read_dir(directory).map_err(|source| ArchiveFsError::Read {
                path: directory.to_path_buf(),
                source,
            })? {
                let entry = entry.map_err(|source| ArchiveFsError::Read {
                    path: directory.to_path_buf(),
                    source,
                })?;
                let path = entry.path();
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    if self.reject_non_utf8_stage {
                        return Err(ArchiveFsError::InvalidStorage {
                            path,
                            reason: "archive staged filename is not UTF-8",
                        });
                    }
                    continue;
                };
                if name.starts_with(STAGED_FILE_PREFIX) {
                    return Err(ArchiveFsError::UnsupportedPlatform {
                        operation: "descriptor-relative staged-artifact recovery",
                        platform: std::env::consts::OS,
                    });
                }
            }
            Ok(())
        }
    }
}

#[cfg(unix)]
fn unix_staged_file_has_canonical_target(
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
                || candidate.st_nlink as u64 != 2
                || candidate.st_size != staged.st_size
            {
                return Ok(false);
            }
            matches = matches.saturating_add(1);
        }
    }
    Ok(matches == 1)
}

/// Publish immutable bytes without clobbering an existing canonical target.
pub(super) fn publish_immutable_bytes(
    directory: &Path,
    expected_directory_identity: ArchiveFileIdentity,
    target: &Path,
    bytes: &[u8],
    profile: &ArchiveFsProfile,
) -> Result<(), ArchiveFsError> {
    if target.parent() != Some(directory) {
        return Err(ArchiveFsError::PathBindingMismatch {
            path: target.to_path_buf(),
        });
    }
    let target_name = target
        .file_name()
        .ok_or_else(|| ArchiveFsError::PathBindingMismatch {
            path: target.to_path_buf(),
        })?;
    #[cfg(unix)]
    {
        let mut before_create = || {};
        let mut before_link = || {};
        publish_immutable_bytes_unix_with_hooks(
            directory,
            expected_directory_identity,
            target,
            target_name,
            bytes,
            profile,
            &mut before_create,
            &mut before_link,
        )
    }
    #[cfg(not(unix))]
    {
        let _ = (expected_directory_identity, target_name, bytes, profile);
        Err(ArchiveFsError::UnsupportedPlatform {
            operation: "descriptor-relative no-reparse immutable publication",
            platform: std::env::consts::OS,
        })
    }
}

/// Unlink one verified immutable artifact and durably record the removal.
pub(super) fn unlink_immutable_archive_file(
    directory: &Path,
    expected_directory_identity: ArchiveFileIdentity,
    target: &Path,
    profile: &ArchiveFsProfile,
) -> Result<(), ArchiveFsError> {
    if target.parent() != Some(directory) {
        return Err(ArchiveFsError::PathBindingMismatch {
            path: target.to_path_buf(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;

        let target_name =
            target
                .file_name()
                .ok_or_else(|| ArchiveFsError::PathBindingMismatch {
                    path: target.to_path_buf(),
                })?;
        let directory_file = open_unix_directory_ancestry(directory)?;
        verify_unix_directory_handle(&directory_file, expected_directory_identity, directory)?;
        let unsafe_target = if profile.open_before_unlink {
            let opened = fs::File::from(
                rustix::fs::openat(
                    &directory_file,
                    target_name,
                    rustix::fs::OFlags::RDONLY
                        | rustix::fs::OFlags::NOFOLLOW
                        | rustix::fs::OFlags::CLOEXEC,
                    rustix::fs::Mode::empty(),
                )
                .map_err(io::Error::from)
                .map_err(|source| ArchiveFsError::Read {
                    path: target.to_path_buf(),
                    source,
                })?,
            );
            let metadata = opened.metadata().map_err(|source| ArchiveFsError::Read {
                path: target.to_path_buf(),
                source,
            })?;
            let named = rustix::fs::statat(
                &directory_file,
                target_name,
                rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
            )
            .map_err(io::Error::from)
            .map_err(|source| ArchiveFsError::Read {
                path: target.to_path_buf(),
                source,
            })?;
            !metadata.is_file()
                || metadata.nlink() != 1
                || !unix_stat_matches_metadata(&named, &metadata, 1)
        } else {
            let named = rustix::fs::statat(
                &directory_file,
                target_name,
                rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
            )
            .map_err(io::Error::from)
            .map_err(|source| ArchiveFsError::Read {
                path: target.to_path_buf(),
                source,
            })?;
            rustix::fs::FileType::from_raw_mode(named.st_mode) != rustix::fs::FileType::RegularFile
                || named.st_nlink as u64 != 1
        };
        if unsafe_target {
            return Err(ArchiveFsError::InvalidStorage {
                path: target.to_path_buf(),
                reason: profile.unlink_invalid,
            });
        }
        rustix::fs::unlinkat(&directory_file, target_name, rustix::fs::AtFlags::empty())
            .map_err(io::Error::from)
            .map_err(|source| ArchiveFsError::Write {
                path: target.to_path_buf(),
                source,
            })?;
        directory_file
            .sync_all()
            .map_err(|source| ArchiveFsError::NamespaceSync {
                path: directory.to_path_buf(),
                source,
            })?;
        verify_unix_directory_handle(&directory_file, expected_directory_identity, directory)
    }
    #[cfg(not(unix))]
    {
        if !profile.open_before_unlink && target.file_name().is_none() {
            return Err(ArchiveFsError::PathBindingMismatch {
                path: target.to_path_buf(),
            });
        }
        let _ = expected_directory_identity;
        Err(ArchiveFsError::UnsupportedPlatform {
            operation: profile.unlink_operation,
            platform: std::env::consts::OS,
        })
    }
}

/// Publish immutable bytes with hooks around descriptor-bound creation/linking.
#[cfg(unix)]
pub(super) fn publish_immutable_bytes_unix_with_hooks(
    directory: &Path,
    expected_directory_identity: ArchiveFileIdentity,
    target: &Path,
    target_name: &OsStr,
    bytes: &[u8],
    profile: &ArchiveFsProfile,
    before_create: &mut dyn FnMut(),
    before_link: &mut dyn FnMut(),
) -> Result<(), ArchiveFsError> {
    validate_archive_root_path(directory)?;
    if !matches!(
        Path::new(target_name).components().next(),
        Some(Component::Normal(_))
    ) || Path::new(target_name).components().count() != 1
    {
        return Err(ArchiveFsError::PathBindingMismatch {
            path: target.to_path_buf(),
        });
    }
    let directory_file = open_unix_directory_ancestry(directory)?;
    verify_unix_directory_handle(&directory_file, expected_directory_identity, directory)?;
    before_create();
    let (mut staged_file, staged_name) =
        create_unix_staged_file(&directory_file).map_err(|source| ArchiveFsError::Write {
            path: directory.to_path_buf(),
            source,
        })?;
    let staged_path = directory.join(&staged_name);
    let mut staged = UnixStagedArtifact {
        directory: &directory_file,
        name: staged_name,
        armed: true,
    };
    staged_file
        .write_all(bytes)
        .and_then(|()| staged_file.sync_all())
        .map_err(|source| ArchiveFsError::Write {
            path: staged_path.clone(),
            source,
        })?;
    let staged_metadata = staged_file
        .metadata()
        .map_err(|source| ArchiveFsError::Read {
            path: staged_path.clone(),
            source,
        })?;
    verify_unix_named_file(
        &directory_file,
        &staged.name,
        &staged_metadata,
        bounded_bytes_len(bytes),
        1,
        profile,
    )
    .map_err(|source| ArchiveFsError::InvalidStorage {
        path: staged_path.clone(),
        reason: profile.staged_publication_reason(&source),
    })?;
    before_link();
    verify_unix_directory_handle(&directory_file, expected_directory_identity, directory)?;
    let published_new = match rustix::fs::linkat(
        &directory_file,
        &staged.name,
        &directory_file,
        target_name,
        rustix::fs::AtFlags::empty(),
    ) {
        Ok(()) => {
            let linked_metadata =
                staged_file
                    .metadata()
                    .map_err(|source| ArchiveFsError::Read {
                        path: staged_path.clone(),
                        source,
                    })?;
            let linked = rustix::fs::statat(
                &directory_file,
                target_name,
                rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
            )
            .map_err(io::Error::from)
            .and_then(|linked| {
                if unix_stat_matches_metadata(&linked, &linked_metadata, 2) {
                    Ok(())
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        profile.published_link_mismatch,
                    ))
                }
            });
            if let Err(source) = linked {
                let _ = rustix::fs::unlinkat(
                    &directory_file,
                    target_name,
                    rustix::fs::AtFlags::empty(),
                );
                let _ = directory_file.sync_all();
                return Err(ArchiveFsError::Write {
                    path: target.to_path_buf(),
                    source,
                });
            }
            true
        }
        Err(rustix::io::Errno::EXIST) => false,
        Err(error) => {
            let _ = staged.unlink();
            let _ = directory_file.sync_all();
            return Err(ArchiveFsError::Write {
                path: target.to_path_buf(),
                source: io::Error::from(error),
            });
        }
    };
    if let Err(unlink_error) = staged.unlink() {
        let rollback = if published_new {
            rustix::fs::unlinkat(&directory_file, target_name, rustix::fs::AtFlags::empty())
        } else {
            Ok(())
        };
        let _ = directory_file.sync_all();
        let source = match rollback {
            Ok(()) => io::Error::from(unlink_error),
            Err(rollback_error) => profile.staged_rollback_error(unlink_error, rollback_error),
        };
        return Err(ArchiveFsError::Write {
            path: staged_path,
            source,
        });
    }
    directory_file
        .sync_all()
        .map_err(|source| ArchiveFsError::NamespaceSync {
            path: directory.to_path_buf(),
            source,
        })?;
    let published = read_bounded_archive_file_at_unix(
        &directory_file,
        target_name,
        bounded_bytes_len(bytes),
        profile,
    )
    .map_err(|source| ArchiveFsError::Read {
        path: target.to_path_buf(),
        source,
    })?;
    if published != bytes {
        return Err(ArchiveFsError::InvalidStorage {
            path: target.to_path_buf(),
            reason: profile.immutable_target_mismatch,
        });
    }
    verify_unix_directory_handle(&directory_file, expected_directory_identity, directory)
}

#[cfg(unix)]
struct UnixStagedArtifact<'directory> {
    directory: &'directory fs::File,
    name: OsString,
    armed: bool,
}

#[cfg(unix)]
impl UnixStagedArtifact<'_> {
    fn unlink(&mut self) -> Result<(), rustix::io::Errno> {
        if self.armed {
            rustix::fs::unlinkat(self.directory, &self.name, rustix::fs::AtFlags::empty())?;
            self.armed = false;
        }
        Ok(())
    }
}

#[cfg(unix)]
impl Drop for UnixStagedArtifact<'_> {
    fn drop(&mut self) {
        let _ = self.unlink();
    }
}

#[cfg(unix)]
fn create_unix_staged_file(directory: &fs::File) -> io::Result<(fs::File, OsString)> {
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

/// Verify that an open directory retains its qualified identity.
#[cfg(unix)]
pub(super) fn verify_unix_directory_handle(
    directory: &fs::File,
    expected: ArchiveFileIdentity,
    path: &Path,
) -> Result<(), ArchiveFsError> {
    let metadata = directory
        .metadata()
        .map_err(|source| ArchiveFsError::Read {
            path: path.to_path_buf(),
            source,
        })?;
    if !metadata.is_dir() || archive_file_identity(&metadata) != expected {
        return Err(ArchiveFsError::InvalidStorage {
            path: path.to_path_buf(),
            reason: "descriptor-relative archive directory identity changed",
        });
    }
    Ok(())
}

#[cfg(unix)]
fn verify_unix_named_file(
    directory: &fs::File,
    name: &OsStr,
    metadata: &fs::Metadata,
    expected_len: u64,
    expected_links: u64,
    profile: &ArchiveFsProfile,
) -> io::Result<()> {
    let entry = rustix::fs::statat(directory, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
        .map_err(io::Error::from)?;
    if !metadata.is_file()
        || metadata.len() != expected_len
        || !unix_stat_matches_metadata(&entry, metadata, expected_links)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            profile.named_file_identity,
        ));
    }
    Ok(())
}

/// Compare one no-follow Unix stat entry with opened-file metadata.
#[cfg(unix)]
pub(super) fn unix_stat_matches_metadata(
    entry: &rustix::fs::Stat,
    metadata: &fs::Metadata,
    expected_links: u64,
) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    rustix::fs::FileType::from_raw_mode(entry.st_mode) == rustix::fs::FileType::RegularFile
        && entry.st_dev as u64 == metadata.dev()
        && entry.st_ino as u64 == metadata.ino()
        && entry.st_nlink as u64 == expected_links
        && metadata.nlink() == expected_links
        && u64::try_from(entry.st_size).ok() == Some(metadata.len())
}

#[cfg(unix)]
fn read_bounded_archive_file_at_unix(
    directory: &fs::File,
    name: &OsStr,
    max_bytes: u64,
    profile: &ArchiveFsProfile,
) -> io::Result<Vec<u8>> {
    let before = rustix::fs::statat(directory, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
        .map_err(io::Error::from)?;
    if rustix::fs::FileType::from_raw_mode(before.st_mode) != rustix::fs::FileType::RegularFile
        || before.st_nlink as u64 != 1
        || u64::try_from(before.st_size)
            .ok()
            .is_none_or(|size| size > max_bytes)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            profile.unix_bounded_file,
        ));
    }
    let mut file = fs::File::from(
        rustix::fs::openat(
            directory,
            name,
            rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(io::Error::from)?,
    );
    let opened_before = file.metadata()?;
    verify_unix_named_file(
        directory,
        name,
        &opened_before,
        opened_before.len(),
        1,
        profile,
    )?;
    if before.st_dev as u64 != archive_file_identity(&opened_before).0
        || before.st_ino as u64 != archive_file_identity(&opened_before).1
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            profile.unix_open_changed,
        ));
    }
    let capacity = usize::try_from(opened_before.len()).unwrap_or(0);
    let mut bytes = Vec::new();
    if profile.fallible_reservation {
        bytes
            .try_reserve_exact(capacity)
            .map_err(|_| io::Error::other("could not reserve bounded archive read buffer"))?;
    } else {
        bytes.reserve_exact(capacity);
    }
    Read::by_ref(&mut file)
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let opened_after = file.metadata()?;
    let after = rustix::fs::statat(directory, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
        .map_err(io::Error::from)?;
    if bounded_bytes_len(&bytes) > max_bytes
        || !archive_file_metadata_unchanged(&opened_before, &opened_after)
        || !unix_stat_matches_metadata(&after, &opened_after, 1)
        || opened_after.len() != bounded_bytes_len(&bytes)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            profile.unix_read_changed,
        ));
    }
    Ok(bytes)
}

/// Create one direct archive directory and durably publish its namespace entry.
pub(super) fn create_direct_directory(path: &Path) -> Result<(), ArchiveFsError> {
    validate_archive_root_path(path)?;
    verify_existing_directory_ancestry(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(ArchiveFsError::InvalidStorage {
                path: path.to_path_buf(),
                reason: "archive path must be a direct directory",
            });
        }
        Ok(_) => return verify_absolute_directory_ancestry(path),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(ArchiveFsError::Write {
                path: path.to_path_buf(),
                source,
            });
        }
    }
    fs::create_dir_all(path).map_err(|source| ArchiveFsError::Write {
        path: path.to_path_buf(),
        source,
    })?;
    let metadata = fs::symlink_metadata(path).map_err(|source| ArchiveFsError::Write {
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ArchiveFsError::InvalidStorage {
            path: path.to_path_buf(),
            reason: "archive path was substituted during directory creation",
        });
    }
    verify_absolute_directory_ancestry(path)?;
    sync_archive_directory(
        path.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(path),
    )
    .map_err(|source| ArchiveFsError::NamespaceSync {
        path: path.to_path_buf(),
        source,
    })
}

impl ArchiveFsProfile {
    /// Open a direct single-link writer lock without following links.
    pub(super) fn open_writer_lock_file(&self, path: &Path) -> Result<fs::File, ArchiveFsError> {
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
            options.mode(0o600);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            options
                .share_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = options
            .open(path)
            .map_err(|source| ArchiveFsError::WriterBusy {
                path: path.to_path_buf(),
                source,
            })?;
        let path_metadata = fs::symlink_metadata(path).map_err(|source| ArchiveFsError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let opened_metadata = file.metadata().map_err(|source| ArchiveFsError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        if path_metadata.file_type().is_symlink()
            || !path_metadata.is_file()
            || !archive_file_is_single_link(&path_metadata)
            || !archive_file_metadata_unchanged(&path_metadata, &opened_metadata)
        {
            return Err(ArchiveFsError::InvalidStorage {
                path: path.to_path_buf(),
                reason: self.writer_lock,
            });
        }
        Ok(file)
    }
}

/// Acquire one non-blocking exclusive writer lease where supported.
pub(super) fn acquire_writer_ownership(file: &fs::File, path: &Path) -> Result<(), ArchiveFsError> {
    #[cfg(unix)]
    rustix::fs::flock(file, rustix::fs::FlockOperation::NonBlockingLockExclusive).map_err(
        |source| ArchiveFsError::WriterBusy {
            path: path.to_path_buf(),
            source: io::Error::from(source),
        },
    )?;
    #[cfg(not(unix))]
    {
        let _ = (file, path);
    }
    Ok(())
}

/// Read the platform-stable identity of file metadata.
#[cfg(unix)]
pub(super) fn archive_file_identity(metadata: &fs::Metadata) -> ArchiveFileIdentity {
    use std::os::unix::fs::MetadataExt as _;
    (metadata.dev(), metadata.ino())
}

/// Read the platform-stable identity of file metadata.
#[cfg(windows)]
pub(super) fn archive_file_identity(metadata: &fs::Metadata) -> ArchiveFileIdentity {
    use std::os::windows::fs::MetadataExt as _;
    (metadata.volume_serial_number(), metadata.file_index())
}

/// Return the unavailable identity on unsupported platforms.
#[cfg(not(any(unix, windows)))]
pub(super) fn archive_file_identity(_metadata: &fs::Metadata) -> ArchiveFileIdentity {}

#[cfg(unix)]
const fn archive_file_identity_available(_identity: ArchiveFileIdentity) -> bool {
    true
}

#[cfg(windows)]
const fn archive_file_identity_available(identity: ArchiveFileIdentity) -> bool {
    identity.0.is_some() && identity.1.is_some()
}

#[cfg(not(any(unix, windows)))]
const fn archive_file_identity_available(_identity: ArchiveFileIdentity) -> bool {
    false
}

/// Return whether one artifact is a single filesystem link.
pub(super) fn archive_file_is_single_link(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        metadata.nlink() == 1
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        metadata.number_of_links() == Some(1)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = metadata;
        false
    }
}

impl ArchiveFsProfile {
    /// Qualify one direct archive directory and return its stable identity.
    pub(super) fn direct_archive_directory_identity(
        &self,
        path: &Path,
    ) -> io::Result<ArchiveFileIdentity> {
        let metadata = fs::symlink_metadata(path)?;
        let identity = archive_file_identity(&metadata);
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || !archive_file_identity_available(identity)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                self.directory_identity,
            ));
        }
        Ok(identity)
    }

    /// Verify that a direct archive directory retains an expected identity.
    pub(super) fn verify_archive_directory_identity(
        &self,
        path: &Path,
        expected: ArchiveFileIdentity,
    ) -> io::Result<()> {
        if self.direct_archive_directory_identity(path)? != expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "archive directory identity changed",
            ));
        }
        Ok(())
    }
}

/// Compare metadata before and after one bounded archive operation.
#[cfg(unix)]
pub(super) fn archive_file_metadata_unchanged(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    archive_file_identity(left) == archive_file_identity(right)
        && left.nlink() == 1
        && right.nlink() == 1
        && left.len() == right.len()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

/// Compare metadata before and after one bounded archive operation.
#[cfg(windows)]
pub(super) fn archive_file_metadata_unchanged(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    archive_file_identity_available(archive_file_identity(left))
        && archive_file_identity(left) == archive_file_identity(right)
        && left.number_of_links() == Some(1)
        && right.number_of_links() == Some(1)
        && left.file_size() == right.file_size()
        && left.last_write_time() == right.last_write_time()
        && left.creation_time() == right.creation_time()
}

/// Metadata comparison is unavailable on unsupported platforms.
#[cfg(not(any(unix, windows)))]
pub(super) fn archive_file_metadata_unchanged(_left: &fs::Metadata, _right: &fs::Metadata) -> bool {
    false
}

impl ArchiveFsProfile {
    /// Read metadata only for a bounded direct single-link archive file.
    pub(super) fn direct_archive_file_metadata(
        &self,
        path: &Path,
        max_bytes: u64,
    ) -> io::Result<fs::Metadata> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink()
            || !metadata.is_file()
            || !archive_file_is_single_link(&metadata)
            || metadata.len() > max_bytes
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, self.direct_file));
        }
        Ok(metadata)
    }

    /// Read one bounded archive file while proving its path and identity stable.
    pub(super) fn read_bounded_archive_file(
        &self,
        path: &Path,
        max_bytes: u64,
    ) -> io::Result<Vec<u8>> {
        let path_before = self.direct_archive_file_metadata(path, max_bytes)?;
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let mut file = options.open(path)?;
        let opened_before = file.metadata()?;
        if !archive_file_identity_available(archive_file_identity(&path_before))
            || !archive_file_metadata_unchanged(&path_before, &opened_before)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                self.direct_open_changed,
            ));
        }
        let capacity = usize::try_from(opened_before.len()).unwrap_or(0);
        let mut bytes = Vec::new();
        if self.fallible_reservation {
            bytes
                .try_reserve_exact(capacity)
                .map_err(|_| io::Error::other("could not reserve bounded archive read buffer"))?;
        } else {
            bytes.reserve_exact(capacity);
        }
        Read::by_ref(&mut file)
            .take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)?;
        let opened_after = file.metadata()?;
        let path_after = fs::symlink_metadata(path)?;
        if bounded_bytes_len(&bytes) > max_bytes
            || path_after.file_type().is_symlink()
            || !path_after.is_file()
            || !archive_file_is_single_link(&path_after)
            || !archive_file_metadata_unchanged(&opened_before, &opened_after)
            || !archive_file_metadata_unchanged(&opened_before, &path_after)
            || opened_after.len() != bounded_bytes_len(&bytes)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                self.direct_read_changed,
            ));
        }
        Ok(bytes)
    }
}

/// Synchronize one archive directory's namespace.
pub(super) fn sync_archive_directory(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let mut options = fs::OpenOptions::new();
        options.read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        options.open(path)?.sync_all()
    }
    #[cfg(not(windows))]
    {
        fs::File::open(path)?.sync_all()
    }
}
