//! NTFS replay ledgers retain the same accepted originals across reads, writes and retries.

use std::{
    fs,
    os::windows::fs::{symlink_dir, symlink_file},
};

use super::*;
use crate::soranet::snapshot_file::write_private_test_file;
use iroha_fs::AtomicWriteStep;

fn stage<'a>(custody: &'a CustodiedSnapshotPath, bytes: &[u8]) -> Temporary<'a> {
    let mut stage = create_temporary_direct_regular_file(custody, "snapshot").unwrap();
    stage.write_all(bytes).unwrap();
    stage.flush().unwrap();
    stage.as_file().sync_all().unwrap();
    stage
}

#[test]
fn lock_pins_ancestry_and_bounded_snapshot_survives_reopen() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("state").join("soranet");
    let path = parent.join("ticket_revocations.norito");
    let custody = CustodiedSnapshotPath::prepare(&path).unwrap();
    assert!(CustodiedSnapshotPath::prepare(&path.join("")).is_err());
    assert!(!parent.join(".lock").try_exists().unwrap());
    assert!(
        read_optional_bounded_regular_file(&custody, 4, "ledger")
            .unwrap()
            .is_none()
    );
    assert!(fs::rename(&parent, root.path().join("other")).is_err());
    assert!(File::open(lock_path(&path)).is_err());
    assert!(fs::remove_file(lock_path(&path)).is_err());
    let abandoned = stage(&custody, b"abandoned");
    let abandoned_path = parent.join(&abandoned.name);
    drop(abandoned);
    assert!(!abandoned_path.try_exists().unwrap());
    for bytes in [b"old!", b"new!"] {
        persist_temporary_snapshot(stage(&custody, bytes), &custody, "ledger").unwrap();
        assert!(File::options().write(true).open(&path).is_err());
        assert_eq!(
            read_optional_bounded_regular_file(&custody, 4, "ledger")
                .unwrap()
                .unwrap(),
            *bytes
        );
        assert_eq!(
            read_optional_bounded_regular_file(&custody, 3, "ledger")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
    drop(custody);
    let reopened = CustodiedSnapshotPath::prepare(&path).unwrap();
    assert_eq!(
        read_optional_bounded_regular_file(&reopened, 4, "ledger")
            .unwrap()
            .unwrap(),
        b"new!"
    );
}

#[test]
fn replacement_preserves_expected_absence_and_exact_predecessor() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ledger");
    let custody = CustodiedSnapshotPath::prepare(&path).unwrap();
    let pending = stage(&custody, b"refuse");
    write_private_test_file(&path, b"existing");
    assert!(persist_temporary_snapshot(pending, &custody, "ledger").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"existing");
    drop(custody);
    let custody = CustodiedSnapshotPath::prepare(&path).unwrap();
    let pending = stage(&custody, b"refuse");
    fs::rename(&path, root.path().join("original")).unwrap();
    write_private_test_file(&path, b"existing");
    assert!(read_optional_bounded_regular_file(&custody, 8, "ledger").is_err());
    assert!(persist_temporary_snapshot(pending, &custody, "ledger").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"existing");
}

#[test]
fn published_error_retains_both_originals_until_retry() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ledger");
    write_private_test_file(&path, b"before");
    let custody = CustodiedSnapshotPath::prepare(&path).unwrap();
    let error = persist_observed(stage(&custody, b"after"), &custody, "ledger", |step| {
        if step == AtomicWriteStep::Published {
            return Err(io::Error::other("injected post-rename refusal"));
        }
        Ok(())
    })
    .unwrap_err();
    assert!(error.to_string().contains("injected"));
    assert!(custody.selected.lock().retired.is_some());
    assert!(File::options().write(true).open(&path).is_err());
    assert_eq!(
        read_optional_bounded_regular_file(&custody, 6, "ledger")
            .unwrap()
            .unwrap(),
        b"after"
    );
    assert!(custody.selected.lock().retired.is_none());
    persist_temporary_snapshot(stage(&custody, b"next"), &custody, "ledger").unwrap();
}

#[test]
fn unsafe_snapshot_sidecar_and_parent_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("private");
    write_private_test_file(&target, b"protected");
    let alias = root.path().join("alias");
    symlink_dir(root.path(), &alias).unwrap();
    assert!(CustodiedSnapshotPath::prepare(&alias.join("ledger")).is_err());
    fs::remove_dir(alias).unwrap();
    for lock in [false, true] {
        let path = root
            .path()
            .join(if lock { "lock-test" } else { "snapshot-test" });
        let entry = if lock { lock_path(&path) } else { path.clone() };
        symlink_file(&target, &entry).unwrap();
        assert!(CustodiedSnapshotPath::prepare(&path).is_err());
        fs::remove_file(&entry).unwrap();
        fs::hard_link(&target, &entry).unwrap();
        assert!(CustodiedSnapshotPath::prepare(&path).is_err());
        fs::remove_file(&entry).unwrap();
        fs::write(&entry, b"inherited DACL").unwrap();
        assert!(CustodiedSnapshotPath::prepare(&path).is_err());
        assert_eq!(fs::read(&entry).unwrap(), b"inherited DACL");
    }
    assert_eq!(fs::read(target).unwrap(), b"protected");
}
