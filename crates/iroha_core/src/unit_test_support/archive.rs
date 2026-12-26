//! Change custody of a real temporary archive, retaining the exact original for retry.

use std::{cell::RefCell, io, path::PathBuf};

#[cfg(windows)]
pub(crate) use crate::sumeragi::test_chain::windows_archive::UnavailableArchive;

/// Hide the original directory until the publication or read attempt finishes.
#[cfg(not(windows))]
pub(crate) struct UnavailableArchive {
    original: PathBuf,
    held: PathBuf,
    replaced: bool,
    restored: bool,
}

#[cfg(not(windows))]
impl UnavailableArchive {
    pub(crate) fn new(original: &std::path::Path) -> Self {
        let held = original.with_extension("original-held");
        assert!(!held.exists());
        std::fs::rename(original, &held).unwrap();
        Self {
            original: original.to_owned(),
            held,
            replaced: false,
            restored: false,
        }
    }

    pub(crate) fn restore(mut self) {
        self.restore_inner().unwrap();
    }

    fn restore_inner(&mut self) -> io::Result<()> {
        if self.replaced {
            std::fs::remove_dir(&self.original)?;
            self.replaced = false;
        }
        if !self.restored {
            std::fs::rename(&self.held, &self.original)?;
            self.restored = true;
        }
        Ok(())
    }
}

#[cfg(not(windows))]
impl Drop for UnavailableArchive {
    fn drop(&mut self) {
        let _ = self.restore_inner();
    }
}

/// Refuse the final namespace check only after the original reader has acquired its graph.
pub(crate) struct NamespaceChange {
    pub(crate) original: PathBuf,
    unavailable: RefCell<Option<UnavailableArchive>>,
}

impl NamespaceChange {
    pub(crate) fn new(chain: &crate::sumeragi::test_chain::CertifiedTestChain) -> Self {
        Self {
            original: chain.kura().store_root().join("native-contexts"),
            unavailable: RefCell::new(None),
        }
    }

    pub(crate) fn replace(&self) {
        let mut slot = self.unavailable.borrow_mut();
        assert!(slot.is_none());
        *slot = Some(UnavailableArchive::new(&self.original));
        // NTFS pins the directory name. On Unix, replace the name with another
        // inode while the reader still holds the original descriptor.
        #[cfg(not(windows))]
        {
            std::fs::create_dir(&self.original).unwrap();
            slot.as_mut().unwrap().replaced = true;
        }
    }

    pub(crate) fn restore(&self) {
        self.unavailable.take().unwrap().restore();
    }

    pub(crate) fn refused(error: &io::Error) -> bool {
        #[cfg(not(windows))]
        let expected = (
            io::ErrorKind::Other,
            "native context record identity changed",
        );
        #[cfg(windows)]
        let expected = (
            io::ErrorKind::PermissionDenied,
            "native object grants another principal access",
        );
        error.kind() == expected.0 && error.to_string() == expected.1
    }
}
