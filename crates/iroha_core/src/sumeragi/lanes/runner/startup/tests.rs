//! Original native startup I/O retries and typed terminal custody.

use super::*;
use iroha_allocation::AllocationBudget;
use std::{
    io,
    sync::{atomic::AtomicUsize, mpsc},
    time::Instant,
};

fn completion(pending: &mut PendingDriver) -> Option<StartupPoll> {
    let deadline = Instant::now() + crate::unit_test_support::HANG_LIMIT;
    loop {
        let observed = pending.poll();
        if !matches!(observed, StartupPoll::Pending) {
            return Some(observed);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::yield_now();
    }
}

#[test]
fn original_record_log_os_failure_retries_same_stage_and_store() {
    let directory = tempfile::tempdir().unwrap();
    let records = Arc::new(
        FileRecordStore::open(
            directory.path().join("records"),
            directory.path().join("installation.log"),
        )
        .unwrap(),
    );
    std::fs::create_dir(records.log_path()).unwrap();
    let original = Arc::clone(&records);
    let attempts = Arc::new(AtomicUsize::new(0));
    let observed_attempts = Arc::clone(&attempts);
    let (send, receive) = mpsc::sync_channel(1);
    let budget = AllocationBudget::new(1 << 20);
    let mut pending = PendingDriver::spawn(
        Hash32([0xf1; 32]), &budget, DriverConfig::default().backoff,
        move |context| -> Result<Option<PreparedLane>, Attempt<StartupPreparationError>> {
            let _log = retry_preparation(context, || {
                let result = original.log().map_err(Attempt::Rejected);
                if observed_attempts.fetch_add(1, Ordering::AcqRel) == 0 {
                    let native = matches!(&result, Err(Attempt::Rejected(error)) if error.raw_os_error().is_some());
                    let _ = send.send(native);
                }
                result
            }, retry_startup_io)?;
            Ok(None)
        },
    ).unwrap();
    let first = receive.recv_timeout(crate::unit_test_support::HANG_LIMIT);
    let restored = std::fs::remove_dir(records.log_path());
    let result = completion(&mut pending);
    drop(pending);
    assert_eq!(budget.reserved_bytes(), 0);
    assert_eq!(Arc::strong_count(&records), 1);
    assert!(
        first.unwrap(),
        "the first refusal must carry actual native OS provenance"
    );
    restored.unwrap();
    assert!(
        matches!(result, Some(StartupPoll::Closed)),
        "original custody log I/O must retry without replacing the startup generation"
    );
    assert!(attempts.load(Ordering::Acquire) >= 2);
    assert!(records.log().unwrap().is_empty());
}

#[derive(Debug)]
struct OriginalCustodyFailure(Arc<AtomicUsize>);
impl core::fmt::Display for OriginalCustodyFailure {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("retained filesystem identity or custody changed")
    }
}
impl std::error::Error for OriginalCustodyFailure {}
impl Drop for OriginalCustodyFailure {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}

#[test]
fn custom_custody_other_stays_terminal_with_its_original_source() {
    let dropped = Arc::new(AtomicUsize::new(0));
    let failure = OriginalCustodyFailure(Arc::clone(&dropped));
    let attempts = Arc::new(AtomicUsize::new(0));
    let original_attempts = Arc::clone(&attempts);
    let budget = AllocationBudget::new(1 << 20);
    let mut pending = PendingDriver::spawn(
        Hash32([0xf2; 32]),
        &budget,
        DriverConfig::default().backoff,
        move |context| -> Result<Option<PreparedLane>, Attempt<StartupPreparationError>> {
            let mut original = Some(io::Error::other(failure));
            retry_preparation::<(), io::Error>(
                context,
                || {
                    original_attempts.fetch_add(1, Ordering::AcqRel);
                    Err(Attempt::Rejected(
                        original
                            .take()
                            .expect("completed custody refusal cannot retry"),
                    ))
                },
                retry_startup_io,
            )?;
            Ok(None)
        },
    )
    .unwrap();
    let result = completion(&mut pending);
    let retained = matches!(pending.poll(), StartupPoll::Failed);
    drop(pending);
    assert_eq!(budget.reserved_bytes(), 0);
    let Some(StartupPoll::PreparationRefused(Attempt::Rejected(StartupPreparationError::Io(
        error,
    )))) = result
    else {
        panic!("terminal native source must remain typed");
    };
    let original = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<OriginalCustodyFailure>())
        .unwrap();
    assert!(Arc::ptr_eq(&original.0, &dropped));
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert!(error.raw_os_error().is_none());
    assert_eq!(
        error.to_string(),
        "retained filesystem identity or custody changed"
    );
    assert_eq!(dropped.load(Ordering::Acquire), 0);
    assert_eq!(attempts.load(Ordering::Acquire), 1);
    assert!(retained);
    drop(error);
    assert_eq!(dropped.load(Ordering::Acquire), 1);
}

#[test]
fn committed_history_retries_only_original_native_io_and_known_temporary_kinds() {
    use crate::sumeragi::driver::StartupHistoryError;
    let directory = tempfile::tempdir().unwrap();
    let physical = std::fs::File::open(directory.path().join("missing")).unwrap_err();
    assert!(physical.raw_os_error().is_some());
    let os_code = physical.raw_os_error();
    let history = StartupHistoryError::Read {
        height: 7,
        source: physical,
    };
    assert!(retry_startup_history(&history));
    let original = StartupPreparationError::from(history);
    assert!(
        matches!(original, StartupPreparationError::History(StartupHistoryError::Read { height: 7, ref source }) if source.raw_os_error() == os_code)
    );
    for kind in [
        io::ErrorKind::WouldBlock,
        io::ErrorKind::Interrupted,
        io::ErrorKind::TimedOut,
    ] {
        assert!(retry_startup_history(&StartupHistoryError::Read {
            height: 7,
            source: io::Error::from(kind)
        }));
    }
    for kind in [
        io::ErrorKind::InvalidData,
        io::ErrorKind::InvalidInput,
        io::ErrorKind::Unsupported,
        io::ErrorKind::Other,
    ] {
        assert!(!retry_startup_history(&StartupHistoryError::Read {
            height: 7,
            source: io::Error::new(kind, "original completed refusal")
        }));
    }
    assert!(!retry_startup_history(&StartupHistoryError::Missing {
        height: 7
    }));
}

#[test]
fn changed_original_directory_custody_is_terminal_without_native_retry() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let original_path = root.join("original");
    let original = iroha_fs::OwnerDirectory::open_or_create(&original_path).unwrap();
    #[cfg(not(windows))]
    let replacement = {
        std::fs::rename(&original_path, root.join("moved")).unwrap();
        iroha_fs::OwnerDirectory::open_or_create(&original_path).unwrap()
    };
    #[cfg(windows)]
    let unavailable = crate::unit_test_support::archive::UnavailableArchive::new(&original_path);
    let error = original.revalidate().unwrap_err();
    #[cfg(not(windows))]
    let expected = (
        io::ErrorKind::Other,
        "retained filesystem identity or custody changed",
    );
    #[cfg(windows)]
    let expected = (
        io::ErrorKind::PermissionDenied,
        "native object grants another principal access",
    );
    assert_eq!(error.kind(), expected.0);
    assert_eq!(error.to_string(), expected.1);
    assert!(error.raw_os_error().is_none());
    let attempts = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&attempts);
    let budget = AllocationBudget::new(1 << 20);
    let mut pending = PendingDriver::spawn(
        Hash32([0xf3; 32]),
        &budget,
        DriverConfig::default().backoff,
        move |context| -> Result<Option<PreparedLane>, Attempt<StartupPreparationError>> {
            retry_preparation(
                context,
                || {
                    calls.fetch_add(1, Ordering::AcqRel);
                    original.revalidate().map_err(Attempt::Rejected)
                },
                retry_startup_io,
            )?;
            Ok(None)
        },
    )
    .unwrap();
    let result = completion(&mut pending);
    let retained = matches!(pending.poll(), StartupPoll::Failed);
    drop(pending);
    assert_eq!(budget.reserved_bytes(), 0);
    #[cfg(not(windows))]
    replacement.revalidate().unwrap();
    #[cfg(windows)]
    unavailable.restore();
    let Some(StartupPoll::PreparationRefused(Attempt::Rejected(StartupPreparationError::Io(
        error,
    )))) = result
    else {
        panic!("actual changed directory custody must remain a typed terminal refusal");
    };
    assert_eq!(error.kind(), expected.0);
    assert!(error.raw_os_error().is_none());
    assert_eq!(error.to_string(), expected.1);
    assert_eq!(
        attempts.load(Ordering::Acquire),
        1,
        "changed original directory custody must not retry as physical I/O"
    );
    assert!(retained);
}

#[test]
fn lane_restart_reads_omitted_key_without_reseed_or_cross_incarnation_authority() {
    use crate::sumeragi::records::{FreshKeyAssertion, install};
    use iroha_sumeragi::testing::{FakeCrypto, TEST_EPOCH};

    let directory = tempfile::tempdir().unwrap();
    let store = FileRecordStore::open(
        directory.path().join("records"),
        directory.path().join("installation.log"),
    )
    .unwrap();
    let crypto = FakeCrypto::new();
    let (global, lane, other) = (Hash32([1; 32]), Hash32([2; 32]), Hash32([3; 32]));
    let a = PublicKey::new(vec![1; 32]).unwrap();
    let b = PublicKey::new(vec![2; 32]).unwrap();
    let epoch = TEST_EPOCH.id;
    let asserted = FreshKeyAssertion::from_operator_flag(true);
    let start = |instance: &Hash32, key: &PublicKey| {
        install_records_with(
            &store,
            &crypto,
            instance,
            epoch,
            &[(key.clone(), false)],
            0,
            |log, candidate, _| {
                assert_eq!(candidate, key, "only the configured key may request a seed");
                may_seed_lane(log, candidate, global, Some(1), 3)
            },
            &mut fresh_store_id,
        )
    };
    for key in [&a, &b] {
        install(
            &store,
            &crypto,
            &global,
            epoch,
            &[(key.clone(), false)],
            1,
            asserted.as_ref(),
        )
        .unwrap();
    }
    let original = start(&lane, &a).unwrap();
    assert!(matches!(original[0].1, RecordState::Present(_)));
    let next = start(&lane, &b).unwrap();
    assert_eq!(next.len(), 2);
    assert_eq!(next[1], (a.clone(), original[0].1.clone(), true));
    assert_eq!(start(&other, &b).unwrap().len(), 1);
    let log = store.log().unwrap();
    let path = store.record_path(&lane, &a);
    std::fs::remove_file(&path).unwrap();
    let missing = start(&lane, &b).unwrap();
    assert_eq!(missing[0], next[0]);
    assert_eq!(missing[1], (a, RecordState::Absent, true));
    assert!(!path.exists());
    std::fs::create_dir(path).unwrap();
    assert!(
        start(&lane, &b).is_err(),
        "a failed retired read must stop startup"
    );
    assert_eq!(store.log().unwrap(), log);
}

#[test]
fn only_a_later_activation_with_continuous_global_installation_may_seed() {
    use crate::sumeragi::records::{FreshKeyAssertion, install, register_generated_key};
    use iroha_sumeragi::testing::{FakeCrypto, TEST_EPOCH};
    let directory = tempfile::tempdir().unwrap();
    let crypto = FakeCrypto::new();
    let key = PublicKey::new(vec![1; 32]).unwrap();
    let keys = [(key.clone(), false)];
    let global = Hash32([1; 32]);
    let epoch = TEST_EPOCH.id;
    let store = FileRecordStore::open(
        directory.path().join("records"),
        directory.path().join("installation.log"),
    )
    .unwrap();
    let start = |instance, boot, active_from| {
        let found = install_records_with(
            &store,
            &crypto,
            &instance,
            epoch,
            &keys,
            0,
            |log, key, _| may_seed_lane(log, key, global, boot, active_from),
            &mut fresh_store_id,
        )
        .unwrap();
        found.into_iter().next().unwrap().1
    };
    // Neither a generated key nor a different global instance proves custody.
    register_generated_key(&store, &key).unwrap();
    assert_eq!(start(Hash32([2; 32]), Some(1), 3), RecordState::Absent);
    let asserted = FreshKeyAssertion::from_operator_flag(true);
    install(&store, &crypto, &global, epoch, &keys, 1, asserted.as_ref()).unwrap();
    assert_eq!(start(Hash32([3; 32]), None, 3), RecordState::Absent);
    assert_eq!(start(Hash32([4; 32]), Some(3), 3), RecordState::Absent);
    // A lane created by genesis cannot sign before G3. A later incarnation has
    // independent authority, even when an earlier lane was already installed.
    let lane = Hash32([5; 32]);
    let fresh = start(lane, Some(1), 3);
    assert!(matches!(fresh, RecordState::Present(_)));
    assert_eq!(start(lane, Some(6), 3), fresh);
    assert!(matches!(
        start(Hash32([6; 32]), Some(6), 9),
        RecordState::Present(_)
    ));
    // Installation reconciles the mismatch before inspecting authority. A
    // second installation must see the durable demotion even with a repaired id.
    let id = store.store_id().unwrap().unwrap();
    store.set_store_id(id ^ 1).unwrap();
    assert_eq!(start(Hash32([7; 32]), Some(6), 9), RecordState::Absent);
    assert_eq!(start(Hash32([8; 32]), Some(6), 9), RecordState::Absent);
    assert_eq!(start(lane, Some(6), 3), fresh);
}
