//! Apple ordered syncs and their durability fence on the host's APFS volume.

use super::*;
use std::{
    os::unix::fs::OpenOptionsExt as _,
    sync::{Mutex, PoisonError},
};

// The fence registry is process-wide; these tests are its only callers in this crate.
static SERIAL: Mutex<()> = Mutex::new(());

fn written(directory: &Path, name: &str) -> File {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(directory.join(name))
        .unwrap();
    file.write_all(b"kagemusha").unwrap();
    file
}

#[test]
fn same_directory_publication_needs_no_global_fence() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let temporary = tempfile::tempdir().unwrap();
    let dir = temporary.path();
    durability_fence().unwrap();
    let staged = written(dir, "staged");
    crate::sync_file_before_rename(&staged).unwrap();
    std::fs::rename(dir.join("staged"), dir.join("published")).unwrap();
    File::open(dir).unwrap().sync_all().unwrap();
    assert_eq!(durability_fence().unwrap(), 0);
    assert_eq!(std::fs::read(dir.join("published")).unwrap(), b"kagemusha");
}

#[test]
fn ordered_syncs_need_one_fence_per_device_and_a_clean_device_none() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    durability_fence().unwrap();
    assert_eq!(
        durability_fence().unwrap(),
        0,
        "nothing ordered since the last fence"
    );
    let file = written(&root, "first");
    sync_file_ordered(&file).unwrap();
    assert_eq!(durability_fence().unwrap(), 1);
    assert_eq!(
        durability_fence().unwrap(),
        0,
        "a fenced device needs no second flush"
    );
    let second = written(&root, "second");
    sync_file_ordered(&second).unwrap();
    sync_file_ordered(&File::open(&root).unwrap()).unwrap();
    sync_file_ordered(&file).unwrap();
    assert_eq!(
        durability_fence().unwrap(),
        1,
        "one flush covers every ordered sync of a device"
    );
}

fn flushes<T>(run: impl FnOnce() -> T) -> (T, usize) {
    let before = apple_sync::COMMIT_FLUSHES.get();
    let value = run();
    (value, apple_sync::COMMIT_FLUSHES.get() - before)
}

#[test]
fn durable_commit_flushes_once_after_every_publication_and_after_an_error() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap().join("store");
    let directory = crate::PrivateDirectory::open_or_create(&root).unwrap();
    let staging = directory.create_child("staging").unwrap();
    let publish = |name: &str| {
        directory.write_atomic_from_staging(&staging, name, b"original", PublishMode::CreateNew)
    };
    let (result, flushed) = flushes(|| {
        crate::durable_commit(
            || {
                publish("intent")?;
                // A commit inside another leaves the flush to the outer one.
                crate::durable_commit(|| publish("record"), |error| error)?;
                directory.sync()
            },
            |error| error,
        )
    });
    result.unwrap();
    assert_eq!(flushed, 1);
    assert_eq!(*directory.read("record", 64).unwrap(), b"original");

    // What a failed commit left visible is flushed as well, and its own error is returned.
    let (result, flushed) = flushes(|| {
        crate::durable_commit(
            || {
                publish("third")?;
                publish("third")
            },
            |_| io::Error::other("the flush must not replace the error of the work"),
        )
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(flushed, 1);

    // Nothing synced needs no flush, and a panic still ends the commit.
    assert_eq!(
        flushes(|| crate::durable_commit(|| Ok(()), |error: io::Error| error)).1,
        0
    );
    let (panicked, flushed) = flushes(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::durable_commit(
                || {
                    publish("fourth")?;
                    panic!("interrupted commit")
                },
                |error| -> io::Error { error },
            )
            .map(|(): ()| ())
        }))
    });
    assert!(panicked.is_err());
    assert_eq!(flushed, 1);
    let ((), flushed) = flushes(|| publish("outside").unwrap());
    assert_eq!(
        flushed, 0,
        "a publication outside a commit flushes by itself"
    );
}

#[test]
fn private_directory_and_custody_file_ordered_syncs_reach_the_fence() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let temporary = tempfile::tempdir().unwrap();
    // Exact ancestry must not encounter the operating-system /var alias.
    let root = temporary.path().canonicalize().unwrap().join("store");
    let directory = crate::PrivateDirectory::open_or_create(&root).unwrap();
    durability_fence().unwrap();
    directory.sync_ordered().unwrap();
    assert_eq!(
        durability_fence().unwrap(),
        1,
        "a directory's ordered sync is fenced"
    );
    drop(written(&root, "journal"));
    directory.sync_custody_file_ordered("journal").unwrap();
    assert_eq!(
        durability_fence().unwrap(),
        1,
        "a custody file's ordered sync is fenced"
    );
    directory.sync().unwrap();
    assert_eq!(
        durability_fence().unwrap(),
        0,
        "a durable sync registers nothing for the fence"
    );
}
