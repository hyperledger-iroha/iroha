//! Local checkpoint publication and custody. Native finality and history use private_fetch tests.
use super::*;
use std::{fs, sync::Barrier, thread};

fn checkpoint() -> Checkpoint {
    Checkpoint {
        network: [1; 32],
        chain: [2; 32],
        height: 2,
        context: [5; 32],
        epoch: 1,
        digest: [6; 32],
        published: 100,
    }
}

fn directory(tmp: &tempfile::TempDir) -> PrivateDirectory {
    let path = tmp.path().canonicalize().unwrap().join("profile");
    PrivateDirectory::open_or_create(path).unwrap()
}

#[test]
fn durable_directory_refuses_missing_or_replaced_lock_without_repair() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(&tmp);
    let initial = checkpoint();
    drop(Profile::enroll(root.retain().unwrap(), &initial).unwrap());
    let state = fs::read(root.path().join(STATE)).unwrap();
    let lock = root.path().join(LOCK);
    let saved = root.path().join("original.lock");
    fs::rename(&lock, &saved).unwrap();
    assert!(Profile::reopen(root.retain().unwrap()).is_err());
    assert!(Profile::enroll(root.retain().unwrap(), &initial).is_err());
    assert!(!lock.exists());

    drop(root.create_lock(LOCK).unwrap());
    assert!(matches!(
        Profile::reopen(root.retain().unwrap()),
        Err(DirectoryError::Continuity)
    ));
    assert!(Profile::enroll(root.retain().unwrap(), &initial).is_err());
    assert_eq!(fs::read(root.path().join(STATE)).unwrap(), state);
    fs::remove_file(&lock).unwrap();
    fs::rename(saved, lock).unwrap();
    let (owner, current) = Profile::reopen(root).unwrap();
    assert_eq!(current, initial);
    owner.persist(Some(&current), &current).unwrap();
}

#[test]
fn durable_directory_binds_the_parent_even_when_the_lock_moves_with_the_state() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(&tmp);
    let initial = checkpoint();
    drop(Profile::enroll(root.retain().unwrap(), &initial).unwrap());
    let other = root.create_child("copy").unwrap();
    for name in [STATE, LOCK] {
        fs::rename(root.path().join(name), other.path().join(name)).unwrap();
    }
    assert!(matches!(
        Profile::reopen(other.retain().unwrap()),
        Err(DirectoryError::Continuity)
    ));
    for name in [STATE, LOCK] {
        fs::rename(other.path().join(name), root.path().join(name)).unwrap();
    }
    let (_, restored) = Profile::reopen(root).unwrap();
    assert_eq!(restored, initial);
}

#[test]
fn durable_directory_has_one_enrollment_winner_and_no_partial_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(&tmp);
    let initial = checkpoint();
    let start = Barrier::new(2);
    thread::scope(|scope| {
        let enroll = || {
            start.wait();
            Profile::enroll(root.retain().unwrap(), &initial).is_ok()
        };
        let other = scope.spawn(enroll);
        assert_ne!(enroll(), other.join().unwrap());
    });
    let (owner, stored) = Profile::reopen(root.retain().unwrap()).unwrap();
    assert_eq!(stored, initial);
    assert!(Profile::reopen(root.retain().unwrap()).is_err());
    drop(owner);

    // Enrollment may stop after either step before the checkpoint.
    let incomplete = root.create_child("incomplete").unwrap();
    let reopened = || Profile::reopen(incomplete.retain().unwrap());
    assert!(matches!(reopened(), Err(DirectoryError::NotEnrolled)));
    let original = incomplete.create_lock(LOCK).unwrap();
    assert!(matches!(reopened(), Err(DirectoryError::NotEnrolled)));
    assert!(Profile::enroll(incomplete.retain().unwrap(), &initial).is_err());
    original.try_lock().unwrap();
    assert!(!incomplete.path().join(STATE).exists());
}

#[test]
fn durable_directory_rejects_damaged_oversized_and_unbound_checkpoints() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(&tmp);
    let initial = checkpoint();
    let profile = Profile::enroll(root.retain().unwrap(), &initial).unwrap();
    let encoded = profile.encode(&initial).unwrap();
    let invalid = profile
        .encode(&Checkpoint {
            epoch: 0,
            ..initial.clone()
        })
        .unwrap();
    drop(profile);
    let mut corrupt = encoded.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    let mut trailing = encoded.clone();
    trailing.push(0);
    for bytes in [
        Vec::new(),
        corrupt,
        trailing,
        invalid,
        norito::encode_canonical(&initial).unwrap(),
        vec![0; MAX_BYTES + 1],
    ] {
        root.write_atomic(STATE, &bytes, PublishMode::Replace)
            .unwrap();
        assert!(Profile::reopen(root.retain().unwrap()).is_err());
        assert_eq!(fs::read(root.path().join(STATE)).unwrap(), bytes);
    }
    root.write_atomic(STATE, &encoded, PublishMode::Replace)
        .unwrap();
    let (_, reopened) = Profile::reopen(root).unwrap();
    assert_eq!(reopened, initial);
}

#[test]
fn durable_directory_compares_the_prior_checkpoint_before_advancing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(&tmp);
    let initial = checkpoint();
    let profile = Profile::enroll(root.retain().unwrap(), &initial).unwrap();
    let next = Checkpoint {
        height: 3,
        context: [7; 32],
        ..initial.clone()
    };
    profile.persist(Some(&initial), &next).unwrap();
    assert!(profile.persist(Some(&initial), &initial).is_err());
    assert!(
        profile
            .require_bytes(&profile.encode(&initial).unwrap())
            .is_err()
    );
    drop(profile);
    let (_, reopened) = Profile::reopen(root).unwrap();
    assert_eq!(reopened, next);
}

#[cfg(unix)]
#[test]
fn durable_directory_rejects_a_second_owner_after_live_lock_substitution() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(&tmp);
    let initial = checkpoint();
    let owner = Profile::enroll(root.retain().unwrap(), &initial).unwrap();
    fs::rename(root.path().join(LOCK), root.path().join("held.lock")).unwrap();
    drop(root.create_lock(LOCK).unwrap());
    assert!(Profile::reopen(root).is_err());
    assert!(owner.persist(Some(&initial), &initial).is_err());
}
