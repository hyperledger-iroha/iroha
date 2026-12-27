//! Retained NTFS directories deny rename. Refuse a real custody check on the pinned object.

use std::{
    ffi::c_void,
    fs::File,
    io,
    os::windows::{fs::OpenOptionsExt as _, io::AsRawHandle as _},
    path::{Path, PathBuf},
};

use iroha_fs::{FileMetadata, OwnerDirectory};

const DACL_SECURITY_INFORMATION: u32 = 4;

/// Run a negative publication or read test with a real custody violation, then
/// restore the exact private descriptor on the same held temporary archive.
///
/// # Panics
/// Panics if the fixture is unsafe, if NTFS fails to apply the custody change,
/// or if the original identity, access or inheritance flags cannot be restored.
pub fn with_unavailable_windows_archive<T>(path: &Path, attempt: impl FnOnce() -> T) -> T {
    let guard = UnavailableArchive::new(path);
    let result = attempt();
    guard.restore();
    result
}

#[allow(unsafe_code)]
#[link(name = "advapi32")]
unsafe extern "system" {
    fn GetKernelObjectSecurity(
        handle: *mut c_void,
        information: u32,
        descriptor: *mut c_void,
        len: u32,
        needed: *mut u32,
    ) -> i32;
    fn SetKernelObjectSecurity(
        handle: *mut c_void,
        information: u32,
        descriptor: *const c_void,
    ) -> i32;
}

/// Keep the original self-relative descriptor, including its inheritance control bits.
#[allow(unsafe_code)]
fn dacl(directory: &File) -> Vec<u32> {
    // A DACL has a 16-bit byte length plus the self-relative descriptor header.
    let mut bytes = vec![0_u32; 16_384 + 5];
    let mut needed = 0;
    // SAFETY: the handle lives through this call and the aligned buffer is writable
    // for the exact length passed. Only the returned descriptor is retained.
    let ok = unsafe {
        GetKernelObjectSecurity(
            directory.as_raw_handle(),
            DACL_SECURITY_INFORMATION,
            bytes.as_mut_ptr().cast(),
            u32::try_from(std::mem::size_of_val(bytes.as_slice())).unwrap(),
            &raw mut needed,
        )
    };
    assert_ne!(ok, 0, "{}", io::Error::last_os_error());
    bytes.truncate(usize::try_from(needed).unwrap().div_ceil(size_of::<u32>()));
    bytes
}

pub(crate) struct UnavailableArchive {
    path: PathBuf,
    directory: File,
    original: Vec<u32>,
    restored: bool,
}

impl UnavailableArchive {
    pub(crate) fn new(path: &Path) -> Self {
        let owner = OwnerDirectory::open(path).unwrap();
        let directory = File::options()
            .access_mode(0x0006_0081) // READ_CONTROL | WRITE_DAC | READ_ATTRIBUTES | LIST_DIRECTORY
            .share_mode(3) // no delete sharing
            .custom_flags(0x0220_0000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
            .open(path)
            .unwrap();
        assert_eq!(
            FileMetadata::of(&directory).unwrap().identity(),
            owner.identity().unwrap()
        );
        let guard = Self {
            path: path.to_owned(),
            original: dacl(&directory),
            directory,
            restored: false,
        };
        // NULL SID cannot identify a user. This non-inheriting write-attributes
        // ACE violates the custody policy without making the fixture writable by anyone else.
        let result = std::process::Command::new("icacls.exe")
            .arg(path)
            .args(["/grant", "*S-1-0-0:(WA)"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        guard.require_original();
        let refused = owner.revalidate().unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            refused.to_string(),
            "native object grants another principal access"
        );
        assert!(OwnerDirectory::open(path).is_err());
        guard
    }

    fn require_original(&self) {
        assert_eq!(
            FileMetadata::symlink_metadata(&self.path)
                .unwrap()
                .identity(),
            FileMetadata::of(&self.directory).unwrap().identity()
        );
    }

    pub(crate) fn restore(mut self) {
        self.restore_inner().unwrap();
        self.require_original();
        assert_eq!(dacl(&self.directory), self.original);
        OwnerDirectory::open(&self.path)
            .unwrap()
            .revalidate()
            .unwrap();
    }

    #[allow(unsafe_code)]
    fn restore_inner(&mut self) -> io::Result<()> {
        if !self.restored {
            // Removing one ACE with icacls can leave SE_DACL_AUTO_INHERITED set.
            // SAFETY: the unmodified self-relative descriptor was read from this
            // same retained handle. Both are live until this operation returns.
            let ok = unsafe {
                SetKernelObjectSecurity(
                    self.directory.as_raw_handle(),
                    DACL_SECURITY_INFORMATION,
                    self.original.as_ptr().cast(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            self.restored = true;
        }
        Ok(())
    }
}

impl Drop for UnavailableArchive {
    fn drop(&mut self) {
        let _ = self.restore_inner();
    }
}

#[test]
fn held_archive_refuses_rename_and_recovers_exact_original_custody() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("original");
    let owner = OwnerDirectory::open_or_create(&path).unwrap();
    let identity = owner.identity().unwrap();
    let moved = path.with_extension("moved");
    assert_eq!(
        std::fs::rename(&path, &moved).unwrap_err().raw_os_error(),
        Some(32)
    );
    assert!(!moved.exists());
    with_unavailable_windows_archive(&path, || {
        assert_eq!(
            owner.revalidate().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    });
    owner.revalidate().unwrap();
    assert_eq!(owner.identity().unwrap(), identity);
}
