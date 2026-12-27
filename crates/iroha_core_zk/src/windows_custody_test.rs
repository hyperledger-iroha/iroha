//! Real custody loss on a disposable, retained NTFS test directory.

use std::{fs, io::ErrorKind, path::Path, process::Command};

/// Prove the existing reader prevents a rename, then invalidate its directory
/// without making it accessible to any other user. The test owns the whole
/// temporary tree and removes it when the negative assertion finishes.
pub(crate) fn invalidate_retained_directory(root: &Path, moved: &Path) {
    assert_eq!(
        fs::rename(root, moved).unwrap_err().raw_os_error(),
        Some(32)
    );
    assert!(!moved.exists());
    let directory = iroha_fs::PrivateDirectory::open(root).unwrap();
    let identity = directory.identity().unwrap();
    // The NULL SID identifies no account. The non-inheriting ACE invalidates
    // the protected private policy without affecting any of the originals.
    let result = Command::new("icacls.exe")
        .arg(root)
        .args(["/grant", "*S-1-0-0:(WA)"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        directory.revalidate().unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        iroha_fs::FileMetadata::symlink_metadata(root)
            .unwrap()
            .identity(),
        identity
    );
}
