//! Read-only Windows custody for immutable snapshot files with counted aliases.

use std::{
    ffi::OsStr,
    io::{self, Read},
};

use crate::{FileSnapshot, OwnerDirectory, checked_name, platform};

/// A read-only snapshot leaf under its original directory and retained ancestors.
///
/// The initial hard-link count does not authenticate the names of the links.
/// The caller must independently validate the complete alias set, bound the
/// read and compare [`Self::snapshot`] before and after streaming. Recheck the
/// aliases and the retained snapshot before accepting the bytes.
pub struct RetainedSnapshotInput {
    inner: platform::RetainedFile,
}

impl OwnerDirectory {
    /// Open one immutable snapshot leaf without following reparse points.
    ///
    /// This retains the initial link count and excludes writers and deletion.
    /// The caller must verify every alias as described by [`RetainedSnapshotInput`].
    ///
    /// # Errors
    /// Refuses invalid names, missing or indirect files, unsafe or changing
    /// custody, conflicting native handles and native I/O errors.
    pub fn open_snapshot_input(
        &self,
        name: impl AsRef<OsStr>,
    ) -> io::Result<RetainedSnapshotInput> {
        Ok(RetainedSnapshotInput {
            inner: self
                .inner
                .open_counted_input(checked_name(name.as_ref())?)?,
        })
    }
}

impl RetainedSnapshotInput {
    /// Revalidate the original handle, name and ancestors and return its native snapshot.
    ///
    /// # Errors
    /// Refuses changed metadata, link count, identity or custody and native I/O errors.
    pub fn snapshot(&self) -> io::Result<FileSnapshot> {
        Ok(FileSnapshot {
            inner: self.inner.snapshot()?,
        })
    }
}

impl Read for RetainedSnapshotInput {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.inner.file_mut().read(buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PublishMode;
    use std::{fs, os::windows::fs::symlink_file};

    #[test]
    fn snapshot_reader_retains_counted_aliases_and_original_ancestry() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("snapshot");
        let owner = OwnerDirectory::open_or_create(&path).unwrap();
        owner
            .write_atomic("chunk", b"original", PublishMode::CreateNew)
            .unwrap();
        let alias = path.join("alias");
        fs::hard_link(path.join("chunk"), &alias).unwrap();
        assert!(owner.open_regular_optional("chunk").is_err());
        assert!(owner.open_retained_regular_optional("alias").is_err());

        let mut input = owner.open_snapshot_input("chunk").unwrap();
        let before = input.snapshot().unwrap();
        assert_eq!(before.local_parts().3[1], 2);
        assert_eq!(before.local_parts().2, 8);
        let second = owner.open_snapshot_input("alias").unwrap();
        assert_eq!(second.snapshot().unwrap(), before);
        drop(second);
        drop(owner);
        assert!(fs::rename(&path, temp.path().join("moved")).is_err());
        assert!(fs::OpenOptions::new().write(true).open(&alias).is_err());
        let mut bytes = [0; 8];
        input.read_exact(&mut bytes).unwrap();
        assert_eq!(input.snapshot().unwrap(), before);
        assert_eq!(&bytes, b"original");
    }

    #[test]
    fn snapshot_reader_refuses_late_links_and_indirect_or_writable_inputs() {
        let temp = tempfile::tempdir().unwrap();
        let owner = OwnerDirectory::open_or_create(temp.path().join("snapshot")).unwrap();
        owner
            .write_atomic("chunk", b"original", PublishMode::CreateNew)
            .unwrap();
        let path = owner.path().join("chunk");
        symlink_file("chunk", owner.path().join("redirect")).unwrap();
        for name in ["redirect", "../chunk", "chunk:stream", "missing"] {
            assert!(owner.open_snapshot_input(name).is_err());
        }
        let writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
        assert!(owner.open_snapshot_input("chunk").is_err());
        drop(writer);
        let input = owner.open_snapshot_input("chunk").unwrap();
        assert_eq!(input.snapshot().unwrap().local_parts().3[1], 1);
        fs::hard_link(&path, owner.path().join("late")).unwrap();
        assert!(input.snapshot().is_err());
        drop(input);
        assert_eq!(fs::read(path).unwrap(), b"original");
    }
}
