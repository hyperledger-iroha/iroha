//! Native durability after reopening a directory with retained read-only ancestors.

use super::*;
use crate::{OwnerDirectory, PrivateDirectory};

#[test]
fn wide_path_extends_only_normal_local_drive_names_once() {
    let short = Path::new(r"C:\store");
    assert_eq!(wide_path(short).unwrap(), wide(short.as_os_str()).unwrap());
    assert_eq!(
        native_long_path(short).unwrap().as_os_str(),
        short.as_os_str()
    );
    let leaf = "界".repeat(245);
    let long = PathBuf::from(r"C:\").join(&leaf);
    let verbatim = PathBuf::from(r"\\?\C:\").join(&leaf);
    let expected = wide(verbatim.as_os_str()).unwrap();
    assert_eq!(wide_path(&long).unwrap(), expected);
    assert_eq!(wide_path(&verbatim).unwrap(), expected);
    assert_eq!(native_long_path(&long).unwrap(), verbatim);
    assert_eq!(native_long_path(&verbatim).unwrap(), verbatim);
    for root in [
        r"C:\..\store",
        r"C:\.\store",
        r"C:\NUL",
        r"C:\dir.",
        r"C:\x:y",
        r"\\host\share",
    ] {
        assert!(wide_path(&Path::new(root).join(&leaf)).is_err(), "{root}");
        assert!(
            native_long_path(&Path::new(root).join(&leaf)).is_err(),
            "{root}"
        );
    }
}

#[test]
fn long_body_paths_keep_their_native_identity_across_publication_and_reopen() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary
        .path()
        .join("validator-界".repeat(11))
        .join("kura-sumeragi-bodies")
        .join("global")
        .join("a".repeat(64))
        .join("00000000000000000002");
    let name = "b".repeat(64);
    assert!(path.as_os_str().encode_wide().count() >= 248);
    let directory = OwnerDirectory::open_or_create(&path).unwrap();
    assert_eq!(directory.path(), path);
    let identity = directory.identity().unwrap();
    directory
        .write_atomic(&name, b"first", PublishMode::CreateNew)
        .unwrap();
    assert!(
        directory
            .write_atomic(&name, b"bad", PublishMode::CreateNew)
            .is_err()
    );
    assert_eq!(&*directory.read_regular(&name, 5).unwrap(), b"first");
    directory
        .write_atomic(&name, b"second", PublishMode::Replace)
        .unwrap();
    drop(directory);
    let reopened = OwnerDirectory::open(&path).unwrap();
    assert_eq!(reopened.identity().unwrap(), identity);
    assert_eq!(&*reopened.read_regular(&name, 6).unwrap(), b"second");
    assert!(reopened.read_regular(&name, 5).is_err());
}

#[test]
fn ancestry_retry_rechecks_every_link_and_propagates_observer_failure() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("store").join("height");
    let directory = OwnerDirectory::open_or_create(&path).unwrap();
    let parent = path.parent().unwrap();
    let failure = directory
        .sync_owned_ancestry(|link| {
            if link == parent {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(())
        })
        .unwrap_err();
    assert_eq!(failure.kind(), io::ErrorKind::Interrupted);
    let mut visited = Vec::new();
    directory
        .sync_owned_ancestry(|link| {
            visited.push(link.to_owned());
            Ok(())
        })
        .unwrap();
    assert_eq!(visited, path.ancestors().collect::<Vec<_>>());
    directory.revalidate().unwrap();
}

#[test]
fn regular_sync_requires_the_exact_original_and_excludes_other_writers() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = OwnerDirectory::open(temporary.path()).unwrap();
    let path = directory.path().join("frame");
    std::fs::write(&path, b"original").unwrap();
    let reader = directory.open_regular_optional("frame").unwrap().unwrap();
    let expected = crate::FileSnapshot::of(&reader, false).unwrap();
    directory.sync_regular_file("frame", expected).unwrap();
    let writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    assert!(directory.sync_regular_file("frame", expected).is_err());
    drop(writer);
    directory.sync_regular_file("frame", expected).unwrap();
    std::fs::rename(&path, path.with_extension("old")).unwrap();
    assert!(directory.sync_regular_file("frame", expected).is_err());
    assert!(!path.exists());
    std::fs::write(&path, b"original").unwrap();
    assert!(directory.sync_regular_file("frame", expected).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
}

#[test]
fn reopened_owner_removal_syncs_its_original_read_only_parent() {
    let temporary = tempfile::tempdir().unwrap();
    let parent_path = temporary.path().join("parent");
    let parent = OwnerDirectory::open_or_create(&parent_path).unwrap();
    let child = parent.create_child("child").unwrap();
    let child_path = child.path().to_path_buf();
    let parent_id = parent.identity().unwrap();
    drop(child);
    drop(parent);
    let original = OwnerDirectory::open(&child_path).unwrap();
    original
        .remove_empty()
        .expect("delete and sync the retained parent");
    assert!(!child_path.exists());
    assert_eq!(
        OwnerDirectory::open(&parent_path)
            .unwrap()
            .identity()
            .unwrap(),
        parent_id
    );
}

#[test]
fn reopened_private_removal_syncs_its_original_read_only_parent() {
    let temporary = tempfile::tempdir().unwrap();
    let parent = PrivateDirectory::open_or_create(temporary.path().join("parent")).unwrap();
    let child = parent.create_child("child").unwrap();
    let path = child.path().to_path_buf();
    drop(child);
    drop(parent);
    PrivateDirectory::open(&path)
        .unwrap()
        .remove_empty()
        .unwrap();
    assert!(!path.exists());
}

#[test]
fn scoped_parent_sync_and_read_pin_sync_preserve_the_original_identity() {
    let temporary = tempfile::tempdir().unwrap();
    let parent = PrivateDirectory::open_or_create(temporary.path().join("parent")).unwrap();
    let child = parent.create_child("child").unwrap();
    let path = child.path().to_path_buf();
    let identity = child.identity().unwrap();
    drop(child);
    let read_pin = Directory::open_reader(&path).unwrap();
    read_pin.sync_parent().unwrap();
    read_pin.sync().unwrap();
    read_pin.revalidate().unwrap();
    assert_eq!(read_pin.identity().unwrap(), identity);
    assert!(std::fs::rename(&path, parent.path().join("substitute")).is_err());
}

#[test]
fn reopened_source_move_syncs_both_original_parents_after_publication() {
    let temporary = tempfile::tempdir().unwrap();
    let source_parent = OwnerDirectory::open_or_create(temporary.path().join("source")).unwrap();
    let child = source_parent.create_child("staging").unwrap();
    let original_path = child.path().to_path_buf();
    let original_id = child.identity().unwrap();
    let source_parent_path = source_parent.path().to_path_buf();
    let source_parent_id = source_parent.identity().unwrap();
    drop(child);
    drop(source_parent);
    let destination = OwnerDirectory::open_or_create(temporary.path().join("destination")).unwrap();
    let original = OwnerDirectory::open(&original_path).unwrap();
    let moved = original.move_no_replace(&destination, "complete").unwrap();
    moved.require_source_absent().unwrap();
    assert_eq!(moved.identity().unwrap(), original_id);
    assert_eq!(
        OwnerDirectory::open(source_parent_path)
            .unwrap()
            .identity()
            .unwrap(),
        source_parent_id
    );
    assert!(!original_path.exists());
    assert!(destination.path().join("complete").is_dir());
}
