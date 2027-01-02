//! Mandatory authenticated-body storage, original-owner retries and source-bound reads.

use std::{
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::{
        LazyLock, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

use iroha_allocation::{AllocationRefusal, ChargedBuffer, release::ReleaseRegistration};
use tokio::sync::{Semaphore, SemaphorePermit};

use super::*;
use crate::{
    sumeragi::{
        body_read::BodyReadPoll,
        body_record::tests::{fixture, fixture_in},
        crypto::BlsCrypto,
    },
    unit_test_support::release_registration,
};

#[cfg(unix)]
#[path = "crash_tests.rs"]
mod crash_tests;

fn fixture_slots(limit: Option<u64>) -> Semaphore {
    // Two independent stores can each pin the full macOS temporary-directory
    // ancestry and a lock. Include read jobs, operation locks and nested scans,
    // and leave half the process limit for unrelated tests.
    const PER_FIXTURE: usize = 32;
    let available = limit
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(usize::MAX);
    Semaphore::new((available / 2 / PER_FIXTURE).max(1))
}

struct TestRoot<'a> {
    directory: tempfile::TempDir,
    _slot: SemaphorePermit<'a>,
}

impl<'a> TestRoot<'a> {
    fn acquire(slots: &'a Semaphore) -> Self {
        // Charge once per root. Reopens and cooperating threads must never wait
        // for a second slot while the first store is live.
        let slot = slots.blocking_acquire().unwrap();
        Self {
            directory: tempfile::tempdir().unwrap(),
            _slot: slot,
        }
    }

    fn path(&self) -> &Path {
        self.directory.path()
    }
}

fn test_root() -> TestRoot<'static> {
    static SLOTS: LazyLock<Semaphore> = LazyLock::new(|| {
        #[cfg(unix)]
        let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile).current;
        #[cfg(not(unix))]
        let limit = None;
        fixture_slots(limit)
    });
    TestRoot::acquire(&SLOTS)
}

#[test]
fn body_store_fixtures_share_the_descriptor_limit() {
    let slots = fixture_slots(Some(256));
    let root = TestRoot::acquire(&slots);
    let _other_cases = slots.try_acquire_many(3).unwrap();
    assert!(slots.try_acquire().is_err());
    drop(root);
    assert_eq!(slots.available_permits(), 1);
    assert_eq!(fixture_slots(Some(32)).available_permits(), 1);
    assert!(fixture_slots(None).available_permits() > 128);
}

fn open(root: &Path, source: &AvailabilitySource, budget: &AllocationBudget) -> FileBodyStore {
    FileBodyStore::open(
        root,
        &source.instance(),
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        budget.clone(),
    )
    .unwrap()
}

fn restored(
    store: &FileBodyStore,
    source: &AvailabilitySource,
    budget: &AllocationBudget,
) -> AvailableBody {
    let mut read = store.begin_read(source.clone()).unwrap();
    assert_eq!(read.source(), source);
    let BodyReadPoll::Ready(job) = read.poll(budget).unwrap() else {
        panic!("complete record")
    };
    assert!(matches!(read.poll(budget), Err(BodyReadError::Completed)));
    job.complete(budget, &BlsCrypto::new())
        .unwrap_or_else(|_| panic!("full signed restoration"))
}

#[test]
fn durable_record_restores_through_actual_signature_and_rs16_verification() {
    let root = test_root();
    let (body, source, budget) = fixture(23572);
    let store = open(root.path(), &source, &budget);
    store.put(&source.block_hash(), &body).unwrap();
    let original_bytes = fs::read(store.body_path(source.height(), &source.block_hash())).unwrap();
    assert_eq!(restored(&store, &source, &budget), body);
    store.put(&source.block_hash(), &body).unwrap();
    assert_eq!(
        fs::read(store.body_path(source.height(), &source.block_hash())).unwrap(),
        original_bytes
    );
    assert_eq!(store.bytes().unwrap(), original_bytes.len() as u64);
    let reopened = open(root.path(), &source, &budget);
    assert_eq!(restored(&reopened, &source, &budget), body);
    reopened.prune_through(source.height()).unwrap();
    assert_eq!(reopened.bytes().unwrap(), 0);
    assert!(matches!(
        reopened.begin_read(source).unwrap().poll(&budget).unwrap(),
        BodyReadPoll::Absent
    ));
}

std::thread_local! {
    pub(super) static PRUNE_PARENT_REPAIRS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn prune_reuses_only_the_current_removal_barrier_and_repairs_absent_retries() {
    #[derive(Default)]
    struct RejectCompletion(AtomicBool);
    impl Faults for RejectCompletion {
        fn before(&self, step: FsStep, _: &Path) -> io::Result<()> {
            if step == FsStep::SyncDir && self.0.swap(false, Ordering::SeqCst) {
                return Err(io::Error::other("prune completion refused"));
            }
            Ok(())
        }
    }

    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let (later, next) = fixture_in(1025, source.height() + 1, &budget);
    let faults = Arc::new(RejectCompletion::default());
    let store = FileBodyStore::open_with_faults(
        root.path(),
        &source.instance(),
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        budget.clone(),
        faults.clone(),
    )
    .unwrap();
    store.put(&source.block_hash(), &body).unwrap();
    store.put(&next.block_hash(), &later).unwrap();

    PRUNE_PARENT_REPAIRS.set(0);
    faults.0.store(true, Ordering::SeqCst);
    let error = store.prune_through(source.height()).unwrap_err();
    assert_eq!(error.to_string(), "prune completion refused");
    assert_eq!(store.heights().unwrap(), [next.height()]);
    assert_eq!(PRUNE_PARENT_REPAIRS.get(), 0);

    // The failure left no original height to remove. Even a second handle
    // must repair the parent before acknowledging completion.
    let reopened = open(root.path(), &source, &budget);
    reopened.prune_through(source.height()).unwrap();
    assert_eq!(PRUNE_PARENT_REPAIRS.get(), 1);
    assert_eq!(restored(&reopened, &next, &budget), later);
    reopened.prune_through(next.height()).unwrap();
    assert_eq!(PRUNE_PARENT_REPAIRS.get(), 1);
    assert!(store.heights().unwrap().is_empty());
    reopened.prune_through(next.height()).unwrap();
    assert_eq!(PRUNE_PARENT_REPAIRS.get(), 2);
}

#[test]
fn retirement_authority_is_local_monotonic_and_never_inferred_from_absence() {
    let root = test_root();
    let (_, source, budget) = fixture(1025);
    let store = open(root.path(), &source, &budget);
    assert!(!store.retirement_authorized(source.height()));
    store.prune_through(source.height()).unwrap();
    store.prune_through(source.height() - 1).unwrap();
    assert!(store.retirement_authorized(source.height()));
    assert!(!store.retirement_authorized(0));
    assert!(!store.retirement_authorized(source.height() + 1));
    assert!(!open(root.path(), &source, &budget).retirement_authorized(source.height()));
}

#[test]
fn read_refusal_keeps_source_and_foreign_pool_is_rejected_before_allocation() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = open(root.path(), &source, &budget);
    store.put(&source.block_hash(), &body).unwrap();
    let mut read = store.begin_read(source.clone()).unwrap();
    let foreign = AllocationBudget::new(budget.limit_bytes());
    assert!(matches!(
        read.poll(&foreign),
        Err(BodyReadError::ForeignBudget)
    ));
    assert_eq!(foreign.reserved_bytes(), 0);
    let reserved = budget.reserved_bytes();
    budget.set_limit_bytes(reserved);
    assert!(matches!(
        read.poll(&budget).unwrap(),
        BodyReadPoll::Pending(_)
    ));
    assert_eq!(read.source(), &source);
    assert_eq!(budget.reserved_bytes(), reserved);
    budget.set_limit_bytes(1 << 25);
    let BodyReadPoll::Ready(job) = read.poll(&budget).unwrap() else {
        panic!("same job resumes")
    };
    assert_eq!(
        job.complete(&budget, &BlsCrypto::new())
            .unwrap_or_else(|_| panic!("restoration")),
        body
    );
}

#[test]
fn corrupt_record_is_an_error_and_never_absence_or_available_custody() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = open(root.path(), &source, &budget);
    store.put(&source.block_hash(), &body).unwrap();
    let path = store.body_path(source.height(), &source.block_hash());
    fs::write(&path, b"not a canonical body record").unwrap();
    let mut read = store.begin_read(source.clone()).unwrap();
    assert!(matches!(read.poll(&budget), Err(BodyReadError::Decode(_))));
    assert!(matches!(read.poll(&budget), Err(BodyReadError::Decode(_))));
    assert!(store.put(&source.block_hash(), &body).is_err());
    assert_eq!(fs::read(path).unwrap(), b"not a canonical body record");
}

#[derive(Default)]
struct FailPublishedSync(AtomicBool);
impl Faults for FailPublishedSync {
    fn before(&self, step: FsStep, path: &Path) -> io::Result<()> {
        if step == FsStep::SyncDir
            && path
                .file_name()
                .and_then(|p| p.to_str())
                .and_then(parse_height)
                .is_some()
            && self.0.load(Ordering::SeqCst)
        {
            return Err(io::Error::other("directory sync refused"));
        }
        Ok(())
    }
}

#[test]
fn new_height_parent_sync_completes_publication_and_is_retried_on_refusal() {
    #[derive(Default)]
    struct RefuseSync(Mutex<Option<PathBuf>>);
    impl Faults for RefuseSync {
        fn before(&self, step: FsStep, path: &Path) -> io::Result<()> {
            if step == FsStep::SyncDir && self.0.lock().as_deref() == Some(path) {
                return Err(io::Error::other("parent sync refused"));
            }
            Ok(())
        }
    }

    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let faults = Arc::new(RefuseSync::default());
    let store = FileBodyStore::open_with_faults(
        root.path(),
        &source.instance(),
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        budget.clone(),
        faults.clone(),
    )
    .unwrap();
    *faults.0.lock() = Some(store.dir().to_owned());
    let path = store.body_path(source.height(), &source.block_hash());
    for _ in 0..2 {
        let error = store.put(&source.block_hash(), &body).unwrap_err();
        assert_eq!(error.to_string(), "parent sync refused");
        let mut pending = store.pending_write.lock();
        let original = pending.as_mut().expect("unacknowledged body");
        let encoded = original.prepared.prepare(&budget).unwrap();
        assert_eq!(fs::read(&path).unwrap(), encoded);
    }
    *faults.0.lock() = None;
    store.put(&source.block_hash(), &body).unwrap();
    assert!(store.pending_write.lock().is_none());
    assert_eq!(restored(&store, &source, &budget), body);
}

#[test]
fn publication_refusal_keeps_the_actual_original_owners_and_encoded_pointer() {
    let root = test_root();
    let (body, source, budget) = fixture(23572);
    let faults = Arc::new(FailPublishedSync::default());
    let store = FileBodyStore::open_with_faults(
        root.path(),
        &source.instance(),
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        budget.clone(),
        faults.clone(),
    )
    .unwrap();
    faults.0.store(true, Ordering::SeqCst);
    assert!(store.put(&source.block_hash(), &body).is_err());
    let owner_pointers = |store: &FileBodyStore| {
        let mut pending = store.pending_write.lock();
        let original = pending.as_mut().unwrap();
        let payload = original.prepared.body().payload().as_slice().as_ptr();
        let frame = original.prepared.body().availability().as_slice().as_ptr();
        let encoded = original.prepared.prepare(&budget).unwrap().as_ptr();
        (payload, frame, encoded)
    };
    let pointers = owner_pointers(&store);
    assert_eq!(pointers.0, body.payload().as_slice().as_ptr());
    assert_eq!(pointers.1, body.availability().as_slice().as_ptr());
    let reserved = budget.reserved_bytes();
    assert!(store.put(&source.block_hash(), &body).is_err());
    assert_eq!(owner_pointers(&store), pointers);
    assert_eq!(budget.reserved_bytes(), reserved);
    faults.0.store(false, Ordering::SeqCst);
    store.put(&source.block_hash(), &body).unwrap();
    assert!(store.pending_write.lock().is_none());
    assert_eq!(restored(&store, &source, &budget), body);
}

#[test]
fn store_requires_the_independent_original_pool_and_source_instance() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let foreign = AllocationBudget::new(budget.limit_bytes());
    let store = open(root.path(), &source, &foreign);
    assert!(store.put(&source.block_hash(), &body).is_err());
    assert!(store.pending_write.lock().is_none());
    assert_eq!(store.bytes().unwrap(), 0);
    let wrong_source = AvailabilitySource::new(
        Hash32([99; 32]),
        source.height(),
        source.block_hash(),
        source.config().clone(),
    )
    .unwrap();
    assert!(store.begin_read(wrong_source).is_err());
}

#[cfg(unix)]
#[test]
fn opened_body_store_refuses_replaced_instance_directory_and_retries_original() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = open(root.path(), &source, &budget);
    let original_path = store.dir().to_owned();
    let retained_path = root.path().join("original-body-instance");
    fs::rename(&original_path, &retained_path).unwrap();
    fs::create_dir(&original_path).unwrap();
    let replacement = open(root.path(), &source, &budget);
    let charged = budget.reserved_bytes();
    let pointer = body.payload().as_slice().as_ptr();
    let error = store
        .put(&source.block_hash(), &body)
        .expect_err("original body store accepted a replaced custody namespace");
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(budget.reserved_bytes(), charged);
    assert!(store.pending_write.lock().is_none());
    assert_eq!(body.payload().as_slice().as_ptr(), pointer);
    assert_eq!(fs::read_dir(&original_path).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&retained_path).unwrap().count(), 1);
    assert_eq!(replacement.bytes().unwrap(), 0);
    assert!(replacement.heights().unwrap().is_empty());
    assert_eq!(store.bytes().unwrap_err().kind(), io::ErrorKind::Other);
    assert_eq!(store.heights().unwrap_err().kind(), io::ErrorKind::Other);
    assert!(
        matches!(store.begin_read(source.clone()), Err(BodyReadError::Io(error)) if error.kind() == io::ErrorKind::Other)
    );
    assert_eq!(
        store.prune_through(source.height()).unwrap_err().kind(),
        io::ErrorKind::Other
    );
    assert!(!store.retirement_authorized(source.height()));
    assert!(!replacement.retirement_authorized(source.height()));
    drop(replacement);
    let foreign = root.path().join("replacement-body-instance");
    fs::rename(&original_path, &foreign).unwrap();
    fs::rename(&retained_path, &original_path).unwrap();
    store.put(&source.block_hash(), &body).unwrap();
    assert_eq!(restored(&store, &source, &budget), body);
    assert_eq!(body.payload().as_slice().as_ptr(), pointer);
    assert!(store.bytes().unwrap() > 0);
    assert_eq!(store.heights().unwrap(), [source.height()]);
    assert_eq!(fs::read_dir(&foreign).unwrap().count(), 1);
    assert!(!store.retirement_authorized(source.height()));
}

#[cfg(unix)]
#[test]
fn body_store_lock_replacement_and_hardlinks_refuse_original_operations() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = open(root.path(), &source, &budget);
    let selected = store.dir.join(LOCK_NAME);
    let original = root.path().join("original-lock");
    fs::rename(&selected, &original).unwrap();
    fs::write(&selected, []).unwrap();
    fs::set_permissions(&selected, fs::Permissions::from_mode(0o600)).unwrap();
    let replacement = open(root.path(), &source, &budget);
    let charged = budget.reserved_bytes();
    assert_eq!(
        store.put(&source.block_hash(), &body).unwrap_err().kind(),
        io::ErrorKind::Other
    );
    assert_eq!(store.bytes().unwrap_err().kind(), io::ErrorKind::Other);
    assert_eq!(store.heights().unwrap_err().kind(), io::ErrorKind::Other);
    assert_eq!(
        store.prune_through(source.height()).unwrap_err().kind(),
        io::ErrorKind::Other
    );
    assert!(!store.retirement_authorized(source.height()));
    assert!(store.pending_write.lock().is_none());
    assert_eq!(budget.reserved_bytes(), charged);
    assert_eq!(replacement.bytes().unwrap(), 0);
    drop(replacement);
    fs::remove_file(&selected).unwrap();
    fs::rename(&original, &selected).unwrap();
    fs::hard_link(&selected, &original).unwrap();
    assert_eq!(
        store.put(&source.block_hash(), &body).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(store.pending_write.lock().is_none());
    fs::remove_file(&original).unwrap();
    store.put(&source.block_hash(), &body).unwrap();
    assert_eq!(restored(&store, &source, &budget), body);
}

/// The complete ancestry is checked when an operation starts and before its result leaves. The
/// steps in between check only what they use below it, so their number does not depend on it.
#[cfg(unix)]
#[test]
fn a_store_operation_walks_its_ancestry_at_its_boundaries() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = open(root.path(), &source, &budget);
    let complete = u64::try_from(store.dir.components().count()).unwrap();
    let opens = |operation: &dyn Fn()| {
        let before = iroha_fs::CustodyWorkV1::current_thread();
        operation();
        iroha_fs::CustodyWorkV1::current_thread()
            .since(before)
            .ancestry_opens
    };
    let put = || store.put(&source.block_hash(), &body).unwrap();
    let operations: [(&str, &dyn Fn()); 4] = [
        ("put", &put),
        ("repeated put", &put),
        ("release", &|| {
            store
                .release(source.height(), &[source.block_hash()])
                .unwrap();
        }),
        ("prune", &|| store.prune_through(source.height()).unwrap()),
    ];
    for (name, operation) in operations {
        let opens = opens(operation);
        assert!(
            (2 * complete..=2 * complete + 6).contains(&opens),
            "{name}: {opens} opens for an ancestry of {complete}"
        );
    }
}

#[cfg(unix)]
struct ReplaceBodyNamespace {
    selected: PathBuf,
    original: PathBuf,
    boundary: FsStep,
    armed: AtomicBool,
}
#[cfg(unix)]
impl Faults for ReplaceBodyNamespace {
    fn before(&self, step: FsStep, _path: &Path) -> io::Result<()> {
        if step == self.boundary && self.armed.swap(false, Ordering::SeqCst) {
            fs::rename(&self.selected, &self.original)?;
            fs::create_dir(&self.selected)?;
        }
        Ok(())
    }
}

#[cfg(unix)]
#[test]
fn prune_rejects_parent_substitution_after_successful_height_removal() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let faults = Arc::new(ReplaceBodyNamespace {
        selected: root
            .path()
            .join("bodies")
            .join(hex::encode(source.instance().0)),
        original: root.path().join("original"),
        boundary: FsStep::SyncDir,
        armed: AtomicBool::new(false),
    });
    let store = FileBodyStore::open_with_faults(
        root.path(),
        &source.instance(),
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        budget,
        faults.clone(),
    )
    .unwrap();
    store.put(&source.block_hash(), &body).unwrap();
    faults.armed.store(true, Ordering::SeqCst);
    store.prune_through(source.height()).unwrap_err();
    assert!(!faults.armed.load(Ordering::SeqCst));
    assert!(!faults.original.join(height_name(source.height())).exists());
    assert_eq!(fs::read_dir(&faults.selected).unwrap().count(), 0);
    fs::remove_dir(&faults.selected).unwrap();
    fs::rename(&faults.original, &faults.selected).unwrap();
    store.prune_through(source.height()).unwrap();
    assert!(store.heights().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn body_publication_retains_original_bytes_across_root_and_height_substitution() {
    for (boundary, height_only) in [
        (FsStep::CreateDir, false),
        (FsStep::CreateTemp, false),
        (FsStep::CreateTemp, true),
    ] {
        let root = test_root();
        let (body, source, budget) = fixture(1025);
        let instance = root
            .path()
            .join("bodies")
            .join(hex::encode(source.instance().0));
        let selected = if height_only {
            instance.join(height_name(source.height()))
        } else {
            instance.clone()
        };
        let faults = Arc::new(ReplaceBodyNamespace {
            selected,
            original: root.path().join("original"),
            boundary,
            armed: AtomicBool::new(false),
        });
        let store = FileBodyStore::open_with_faults(
            root.path(),
            &source.instance(),
            Arc::new(BlsCrypto::new()),
            BodyLimits::default(),
            budget.clone(),
            faults.clone(),
        )
        .unwrap();
        faults.armed.store(true, Ordering::SeqCst);
        assert_eq!(
            store.put(&source.block_hash(), &body).unwrap_err().kind(),
            io::ErrorKind::Other
        );
        assert!(!faults.armed.load(Ordering::SeqCst));
        assert_eq!(fs::read_dir(&faults.selected).unwrap().count(), 0);
        let pointer = store
            .pending_write
            .lock()
            .as_mut()
            .unwrap()
            .prepared
            .prepare(&budget)
            .unwrap()
            .as_ptr();
        let charged = budget.reserved_bytes();
        assert_eq!(
            store.put(&source.block_hash(), &body).unwrap_err().kind(),
            io::ErrorKind::Other
        );
        assert_eq!(fs::read_dir(&faults.selected).unwrap().count(), 0);
        // The original encoded owner remains present; repair only its exact namespace.
        assert_eq!(
            store
                .pending_write
                .lock()
                .as_ref()
                .unwrap()
                .prepared
                .body()
                .payload()
                .as_slice()
                .as_ptr(),
            body.payload().as_slice().as_ptr()
        );
        assert_eq!(budget.reserved_bytes(), charged);
        fs::remove_dir(&faults.selected).unwrap();
        fs::rename(&faults.original, &faults.selected).unwrap();
        assert_eq!(
            store
                .pending_write
                .lock()
                .as_mut()
                .unwrap()
                .prepared
                .prepare(&budget)
                .unwrap()
                .as_ptr(),
            pointer
        );
        store.put(&source.block_hash(), &body).unwrap();
        assert!(store.pending_write.lock().is_none());
        assert_eq!(restored(&store, &source, &budget), body);
    }
}

#[cfg(unix)]
#[test]
fn retained_body_reader_refuses_replaced_root_and_same_byte_foreign_file_then_retries() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = open(root.path(), &source, &budget);
    store.put(&source.block_hash(), &body).unwrap();
    let mut read = store.begin_read(source.clone()).unwrap();
    let charged = budget.reserved_bytes();
    let original_root = root.path().join("original-instance");
    fs::rename(&store.dir, &original_root).unwrap();
    fs::create_dir(&store.dir).unwrap();
    assert!(
        matches!(read.poll(&budget), Err(BodyReadError::Io(error)) if error.kind()==io::ErrorKind::Other)
    );
    assert_eq!(budget.reserved_bytes(), charged);
    fs::remove_dir(&store.dir).unwrap();
    fs::rename(&original_root, &store.dir).unwrap();
    let selected = store.dir.join(height_name(source.height()));
    let original_height = root.path().join("original-height");
    fs::rename(&selected, &original_height).unwrap();
    fs::create_dir(&selected).unwrap();
    let name = hex::encode(source.block_hash().0);
    fs::copy(original_height.join(&name), selected.join(&name)).unwrap();
    assert!(
        matches!(read.poll(&budget), Err(BodyReadError::Io(error)) if error.kind()==io::ErrorKind::Other)
    );
    let retained = budget.reserved_bytes();
    assert!(
        retained > charged,
        "the exact original read backing must remain funded"
    );
    assert!(
        matches!(read.poll(&budget), Err(BodyReadError::Io(error)) if error.kind()==io::ErrorKind::Other)
    );
    assert_eq!(budget.reserved_bytes(), retained);
    fs::remove_file(selected.join(&name)).unwrap();
    fs::remove_dir(&selected).unwrap();
    fs::rename(&original_height, &selected).unwrap();
    let BodyReadPoll::Ready(restoration) = read.poll(&budget).unwrap() else {
        panic!("original read must resume")
    };
    assert_eq!(read.source(), &source);
    assert_eq!(
        restoration
            .complete(&budget, &BlsCrypto::new())
            .unwrap_or_else(|(_, error)| panic!("original signed body: {error:?}")),
        body
    );
    assert!(matches!(read.poll(&budget), Err(BodyReadError::Completed)));
}

#[test]
fn original_body_read_can_be_pruned_and_reports_only_actual_missing_source() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = open(root.path(), &source, &budget);
    store.put(&source.block_hash(), &body).unwrap();
    let mut read = store.begin_read(source.clone()).unwrap();
    let charged = budget.reserved_bytes();
    budget.set_limit_bytes(charged);
    assert!(matches!(
        read.poll(&budget).unwrap(),
        BodyReadPoll::Pending(_)
    ));
    store.prune_through(source.height()).unwrap();
    assert!(store.retirement_authorized(source.height()));
    assert_eq!(store.bytes().unwrap(), 0);
    assert!(store.heights().unwrap().is_empty());
    budget.set_limit_bytes(1 << 25);
    assert!(
        matches!(read.poll(&budget), Err(BodyReadError::Io(error)) if error.kind()==io::ErrorKind::NotFound)
    );
    assert_eq!(read.source(), &source);
    drop(read);
    assert_eq!(budget.reserved_bytes(), charged);
}

// Exercise the exact child-open/held-file-validation window without timing sleeps.
// With no operation lock, the cooperating prune completes inside that window; with
// the lock, it announces its failed nonblocking probe and then waits for the reader.
#[cfg(unix)]
fn prune_during_child_validation<T>(
    store: Arc<FileBodyStore>,
    height: u64,
    read: impl FnOnce() -> T,
) -> (T, bool) {
    use std::sync::mpsc;

    let (start_tx, start_rx) = mpsc::sync_channel(0);
    let (observed_tx, observed_rx) = mpsc::sync_channel(0);
    let worker = std::thread::spawn(move || {
        start_rx
            .recv_timeout(crate::unit_test_support::HANG_LIMIT)
            .unwrap();
        let probe = File::open(store.dir().join(LOCK_NAME)).unwrap();
        let blocked = match probe.try_lock() {
            Ok(()) => false,
            Err(std::fs::TryLockError::WouldBlock) => true,
            Err(error) => panic!("operation lock probe failed: {error}"),
        };
        drop(probe);
        if blocked {
            observed_tx.send(()).unwrap();
            store.prune_through(height).unwrap();
        } else {
            store.prune_through(height).unwrap();
            observed_tx.send(()).unwrap();
        }
        blocked
    });
    let result = crate::sumeragi::artifact_read::with_child_revalidation_hook(
        move || {
            start_tx.send(()).unwrap();
            observed_rx
                .recv_timeout(crate::unit_test_support::HANG_LIMIT)
                .unwrap();
        },
        read,
    );
    (result, worker.join().unwrap())
}

#[cfg(unix)]
#[test]
fn body_read_open_serializes_child_validation_with_cooperative_prune() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = Arc::new(open(root.path(), &source, &budget));
    store.put(&source.block_hash(), &body).unwrap();
    let (result, prune_waited) =
        prune_during_child_validation(store.clone(), source.height(), || {
            store.begin_read(source.clone())
        });
    let mut read = result.unwrap_or_else(|error| panic!("original open failed: {error}"));
    assert!(prune_waited, "retirement crossed original file admission");
    assert_eq!(read.source(), &source);
    assert!(store.retirement_authorized(source.height()));
    assert_eq!(store.bytes().unwrap(), 0);
    assert!(
        matches!(read.poll(&budget), Err(BodyReadError::Io(error)) if error.kind() == io::ErrorKind::NotFound),
        "a later completed prune must retain the existing explicit retirement handoff"
    );
}

#[cfg(unix)]
#[test]
fn body_read_poll_serializes_child_validation_with_cooperative_prune() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = Arc::new(open(root.path(), &source, &budget));
    store.put(&source.block_hash(), &body).unwrap();
    let mut read = store.begin_read(source.clone()).unwrap();
    let (result, prune_waited) =
        prune_during_child_validation(store.clone(), source.height(), || read.poll(&budget));
    let BodyReadPoll::Ready(restoration) =
        result.unwrap_or_else(|error| panic!("original read failed: {error}"))
    else {
        panic!("the original body must finish before cooperating retirement")
    };
    assert!(prune_waited, "retirement crossed held-file validation");
    assert_eq!(read.source(), &source);
    assert!(store.retirement_authorized(source.height()));
    assert_eq!(store.bytes().unwrap(), 0);
    assert_eq!(
        restoration
            .complete(&budget, &BlsCrypto::new())
            .unwrap_or_else(|(_, error)| panic!("original signed body: {error:?}")),
        body
    );
}

#[cfg(unix)]
#[test]
fn body_read_validation_still_rejects_uncooperative_hardlinks() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = open(root.path(), &source, &budget);
    store.put(&source.block_hash(), &body).unwrap();
    let mut read = store.begin_read(source.clone()).unwrap();
    let original = store.body_path(source.height(), &source.block_hash());
    let extra = root.path().join("extra-body-link");
    let extra_hook = extra.clone();
    let result = crate::sumeragi::artifact_read::with_child_revalidation_hook(
        move || fs::hard_link(original, extra_hook).unwrap(),
        || read.poll(&budget),
    );
    assert!(
        matches!(result, Err(BodyReadError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied)
    );
    assert!(!store.retirement_authorized(source.height()));
    fs::remove_file(extra).unwrap();
    let BodyReadPoll::Ready(restoration) = read.poll(&budget).unwrap() else {
        panic!("the retained original read must recover after the same inode is repaired")
    };
    assert_eq!(
        restoration
            .complete(&budget, &BlsCrypto::new())
            .unwrap_or_else(|(_, error)| panic!("original signed body: {error:?}")),
        body
    );
}

const READ_UNWIND: &str = "original physical read unwound";
const PUBLICATION_UNWIND: &str = "original body refund callback unwound";

struct RefundProbe {
    store: Arc<FileBodyStore>,
    operation: File,
    calls: AtomicUsize,
    observed: OnceLock<io::Result<u64>>,
    unwind_on_wake: bool,
}

impl RefundProbe {
    fn new(store: &Arc<FileBodyStore>, unwind_on_wake: bool) -> Arc<Self> {
        // Pre-open an independent handle so the lock probe needs no new descriptor.
        let operation = store
            .custody
            .directory
            .open_existing_lock(LOCK_NAME)
            .unwrap();
        Arc::new(Self {
            store: Arc::clone(store),
            operation,
            calls: AtomicUsize::new(0),
            observed: OnceLock::new(),
            unwind_on_wake,
        })
    }

    fn reenter(&self) -> io::Result<u64> {
        // Never block on a guard that the interrupted operation might still own.
        let pending = self.store.pending_write.try_lock().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "refund ran under the pending write lock",
            )
        })?;
        self.operation.try_lock()?;
        self.operation.unlock()?;
        drop(pending);
        self.store.bytes()
    }

    fn observed_bytes(&self) -> Result<u64, &io::Error> {
        assert_eq!(self.calls.load(Ordering::SeqCst), 1);
        self.observed
            .get()
            .expect("refund probe completed")
            .as_ref()
            .copied()
    }
}

impl Wake for RefundProbe {
    fn wake(self: Arc<Self>) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        // The read may already be unwinding. Assert the result only after catch_unwind.
        let _ = self.observed.set(self.reenter());
        if self.unwind_on_wake && !std::thread::panicking() {
            resume_unwind(Box::new(PUBLICATION_UNWIND));
        }
    }
}

#[test]
fn body_read_refund_callbacks_reenter_after_physical_read_lock_release() {
    for (unwind, fail_scan) in [(false, false), (true, false), (true, true)] {
        let root = test_root();
        let (body, source, budget) = fixture(1025);
        let store = Arc::new(open(root.path(), &source, &budget));
        store.put(&source.block_hash(), &body).unwrap();
        let mut read = store.begin_read(source).unwrap();
        let scan_error = fail_scan.then(|| {
            // A file in a height directory's place makes the real reentrant scan
            // fail deterministically without exhausting other tests' descriptors.
            fs::write(store.dir().join(height_name(body.header().height + 1)), []).unwrap();
            store.bytes().unwrap_err().kind()
        });
        let refund = ChargedBuffer::<u8>::new(1, &budget).unwrap();
        let mut registration = release_registration(&budget);
        let probe = RefundProbe::new(&store, false);
        let waker = Waker::from(probe.clone());
        let AllocationRefusal::Capacity { release, .. } =
            budget.try_reserve_bytes(budget.limit_bytes()).unwrap_err()
        else {
            panic!("an occupied original pool supplies the release observation")
        };
        assert_eq!(
            registration.poll_wait(&release, &mut Context::from_waker(&waker)),
            Poll::Pending
        );
        let result = catch_unwind(AssertUnwindSafe(|| {
            crate::sumeragi::artifact_read::with_child_revalidation_hook(
                move || {
                    drop(refund);
                    if unwind {
                        resume_unwind(Box::new(READ_UNWIND));
                    }
                },
                || read.poll(&budget),
            )
        }));
        if unwind {
            let Err(payload) = result else {
                panic!("the physical read must unwind");
            };
            assert_eq!(payload.downcast_ref::<&str>(), Some(&READ_UNWIND));
        } else {
            assert!(matches!(result.unwrap().unwrap(), BodyReadPoll::Ready(_)));
        }
        if let Some(kind) = scan_error {
            assert_eq!(probe.observed_bytes().unwrap_err().kind(), kind);
        } else {
            assert!(probe.observed_bytes().unwrap() > 0);
        }
        assert_eq!(
            registration.poll_wait(&release, &mut Context::from_waker(&waker)),
            Poll::Ready(())
        );
    }
}

#[test]
fn distinct_body_handles_share_one_capacity_lock_and_retained_loser_retries_after_prune() {
    let root = test_root();
    let (first_body, first_source, first_budget) = fixture(1025);
    let (second_body, second_source, second_budget) = fixture(3000);
    assert_eq!(first_source.instance(), second_source.instance());
    assert_ne!(first_source.block_hash(), second_source.block_hash());
    let encoded_len = |body: &AvailableBody, budget: &AllocationBudget| {
        u64::try_from(
            PreparedBodyWrite::new(body.clone())
                .prepare(budget)
                .unwrap()
                .len(),
        )
        .unwrap()
    };
    let limit =
        encoded_len(&first_body, &first_budget).max(encoded_len(&second_body, &second_budget));
    let first = FileBodyStore::open(
        root.path(),
        &first_source.instance(),
        Arc::new(BlsCrypto::new()),
        BodyLimits { max_bytes: limit },
        first_budget.clone(),
    )
    .unwrap();
    let second = FileBodyStore::open(
        root.path(),
        &second_source.instance(),
        Arc::new(BlsCrypto::new()),
        BodyLimits { max_bytes: limit },
        second_budget.clone(),
    )
    .unwrap();
    let start = std::sync::Barrier::new(2);
    let (first_result, second_result) = std::thread::scope(|scope| {
        let one = scope.spawn(|| {
            start.wait();
            first.put(&first_source.block_hash(), &first_body)
        });
        let two = scope.spawn(|| {
            start.wait();
            second.put(&second_source.block_hash(), &second_body)
        });
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_ne!(first_result.is_ok(), second_result.is_ok());
    let (loser, source, body, budget, failure) = if first_result.is_err() {
        (
            &first,
            first_source,
            &first_body,
            &first_budget,
            first_result,
        )
    } else {
        (
            &second,
            second_source,
            &second_body,
            &second_budget,
            second_result,
        )
    };
    assert_eq!(failure.unwrap_err().kind(), io::ErrorKind::StorageFull);
    assert!(loser.bytes().unwrap() <= limit);
    let pointer = loser
        .pending_write
        .lock()
        .as_mut()
        .unwrap()
        .prepared
        .prepare(budget)
        .unwrap()
        .as_ptr();
    let charged = budget.reserved_bytes();
    loser.prune_through(source.height()).unwrap();
    assert_eq!(loser.bytes().unwrap(), 0);
    assert_eq!(
        loser
            .pending_write
            .lock()
            .as_mut()
            .unwrap()
            .prepared
            .prepare(budget)
            .unwrap()
            .as_ptr(),
        pointer
    );
    assert_eq!(budget.reserved_bytes(), charged);
    loser.put(&source.block_hash(), body).unwrap();
    assert!(loser.pending_write.lock().is_none());
    assert_eq!(&restored(loser, &source, budget), body);
}

#[test]
fn explicit_retirement_releases_only_pending_height_and_preserves_original_publication_bytes() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let faults = Arc::new(FailPublishedSync::default());
    let store = FileBodyStore::open_with_faults(
        root.path(),
        &source.instance(),
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        budget.clone(),
        faults.clone(),
    )
    .unwrap();
    faults.0.store(true, Ordering::SeqCst);
    assert!(store.put(&source.block_hash(), &body).is_err());
    assert!(
        store
            .pending_write
            .lock()
            .as_ref()
            .unwrap()
            .directory
            .is_some()
    );
    let pointer = store
        .pending_write
        .lock()
        .as_mut()
        .unwrap()
        .prepared
        .prepare(&budget)
        .unwrap()
        .as_ptr();
    let charged = budget.reserved_bytes();
    faults.0.store(false, Ordering::SeqCst);
    store.prune_through(source.height()).unwrap();
    assert!(store.retirement_authorized(source.height()));
    assert!(
        store
            .pending_write
            .lock()
            .as_ref()
            .unwrap()
            .directory
            .is_none()
    );
    assert_eq!(
        store
            .pending_write
            .lock()
            .as_mut()
            .unwrap()
            .prepared
            .prepare(&budget)
            .unwrap()
            .as_ptr(),
        pointer
    );
    assert_eq!(budget.reserved_bytes(), charged);
    assert_eq!(store.bytes().unwrap(), 0);
    store.put(&source.block_hash(), &body).unwrap();
    assert_eq!(restored(&store, &source, &budget), body);
}

/// A failed publication whose height is then retired is abandoned by the driver: its persistence
/// queue drops a queued body at or below a pruned height and never writes it again. The next
/// height's different body replaces that pending original (releasing its original-pool charge)
/// instead of failing with `WouldBlock` on every retry. A different body above the retired height
/// still waits for the pending original, and the same original is still retried after the prune.
#[test]
fn abandoned_pruned_original_does_not_block_a_later_height() {
    let root = test_root();
    let budget = AllocationBudget::new(1 << 25);
    let (first, first_source) = fixture_in(1025, 1, &budget);
    let (second, second_source) = fixture_in(2048, 2, &budget);
    let (third, third_source) = fixture_in(3000, 3, &budget);
    let faults = Arc::new(FailPublishedSync::default());
    let store = FileBodyStore::open_with_faults(
        root.path(),
        &first_source.instance(),
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        budget.clone(),
        faults.clone(),
    )
    .unwrap();
    let idle = budget.reserved_bytes();
    faults.0.store(true, Ordering::SeqCst);
    assert!(store.put(&first_source.block_hash(), &first).is_err());
    assert!(store.pending_write.lock().is_some());
    // Not retired: another body waits for the pending original (the queue retries it first).
    assert_eq!(
        store
            .put(&second_source.block_hash(), &second)
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    faults.0.store(false, Ordering::SeqCst);
    store.prune_through(first_source.height()).unwrap();
    let published = store.put(&second_source.block_hash(), &second);
    assert!(
        published.is_ok(),
        "a retired failed original must not block a later height"
    );
    assert!(store.pending_write.lock().is_none());
    assert_eq!(
        budget.reserved_bytes(),
        idle,
        "the abandoned original's prepared bytes were released"
    );
    assert_eq!(restored(&store, &second_source, &budget), second);
    assert_eq!(store.heights().unwrap(), [second_source.height()]);
    // A failed original above every retired height keeps its place.
    faults.0.store(true, Ordering::SeqCst);
    assert!(store.put(&third_source.block_hash(), &third).is_err());
    faults.0.store(false, Ordering::SeqCst);
    store.put(&third_source.block_hash(), &third).unwrap();
    assert_eq!(restored(&store, &third_source, &budget), third);
}

#[test]
fn release_cancels_only_readers_of_the_original_file_after_republication() {
    let root = test_root();
    let budget = AllocationBudget::new(1 << 25);
    let (body, source) = fixture_in(1025, 2, &budget);
    let (other, sibling) = fixture_in(2048, 2, &budget);
    let store = open(root.path(), &source, &budget);
    store.put(&source.block_hash(), &body).unwrap();
    store.put(&sibling.block_hash(), &other).unwrap();
    let mut original = store.begin_read(source.clone()).unwrap();
    let mut untouched = store.begin_read(sibling.clone()).unwrap();

    // Suspend both physical reads before decoding. Only one file is released.
    let limit = budget.limit_bytes();
    budget.set_limit_bytes(budget.reserved_bytes());
    for read in [&mut original, &mut untouched] {
        assert!(matches!(read.poll(&budget), Ok(BodyReadPoll::Pending(_))));
    }
    budget.set_limit_bytes(limit);
    store
        .release(source.height(), &[source.block_hash()])
        .unwrap();
    assert!(!store.retirement_authorized(source.height()));
    // Unix can reuse the name while the old descriptor is still open.
    #[cfg(unix)]
    store.put(&source.block_hash(), &body).unwrap();
    assert!(
        matches!(original.poll(&budget), Ok(BodyReadPoll::Absent)),
        "the released physical read must report absence"
    );
    // Windows may keep the name delete-pending until the descriptor closes.
    #[cfg(windows)]
    store.put(&source.block_hash(), &body).unwrap();
    assert!(matches!(original.poll(&budget), Ok(BodyReadPoll::Absent)));
    assert_eq!(original.source(), &source);
    let BodyReadPoll::Ready(job) = untouched.poll(&budget).unwrap() else {
        panic!("the other open file at this height stays readable")
    };
    assert_eq!(
        job.complete(&budget, &BlsCrypto::new())
            .unwrap_or_else(|_| panic!("restore the original sibling")),
        other
    );
    assert_eq!(restored(&store, &source, &budget), body);
}

#[test]
fn removal_sync_refusal_releases_only_the_unlinked_originals_before_retry() {
    let root = test_root();
    let budget = AllocationBudget::new(1 << 25);
    let (first, source) = fixture_in(1025, 2, &budget);
    let (second, sibling) = fixture_in(2048, 2, &budget);
    let (kept, kept_source) = fixture_in(3072, 2, &budget);
    let faults = Arc::new(FailPublishedSync::default());
    let store = FileBodyStore::open_with_faults(
        root.path(),
        &source.instance(),
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        budget.clone(),
        faults.clone(),
    )
    .unwrap();
    let hashes = [source.block_hash(), sibling.block_hash()];
    store.put(&hashes[0], &first).unwrap();
    store.put(&hashes[1], &second).unwrap();
    store.put(&kept_source.block_hash(), &kept).unwrap();
    let mut reads = [&source, &sibling, &kept_source]
        .map(|source| (source, store.begin_read(source.clone()).unwrap()));
    let limit = budget.limit_bytes();
    budget.set_limit_bytes(budget.reserved_bytes());
    for (_, read) in &mut reads {
        assert!(matches!(read.poll(&budget), Ok(BodyReadPoll::Pending(_))));
    }
    budget.set_limit_bytes(limit);

    // Both names are gone, and the one directory sync that makes that durable is refused.
    faults.0.store(true, Ordering::SeqCst);
    let error = store.release(source.height(), &hashes).unwrap_err();
    assert_eq!(error.to_string(), "directory sync refused");
    assert!(!store.retirement_authorized(source.height()));
    let [first_read, second_read, (_, mut kept_read)] = reads;
    for (source, mut read) in [first_read, second_read] {
        assert!(
            matches!(read.poll(&budget), Ok(BodyReadPoll::Absent)),
            "a failed directory sync must not strand the original released reader"
        );
        assert_eq!(read.source(), source);
    }
    // Even a retry containing only an already absent name owes a barrier.
    let retry = store.release(source.height(), &hashes[..1]).unwrap_err();
    assert_eq!(retry.to_string(), "directory sync refused");
    faults.0.store(false, Ordering::SeqCst);
    let BodyReadPoll::Ready(job) = kept_read.poll(&budget).unwrap() else {
        panic!("a body outside the release keeps its original read")
    };
    let actual = job
        .complete(&budget, &BlsCrypto::new())
        .unwrap_or_else(|_| panic!("full signed restoration"));
    assert_eq!(actual, kept);
    store.release(source.height(), &hashes).unwrap();
    let left: Vec<_> = store
        .stored()
        .unwrap()
        .into_iter()
        .map(|body| body.1)
        .collect();
    assert_eq!(left, [kept_source.block_hash()]);
    store.put(&hashes[0], &first).unwrap();
    assert_eq!(restored(&store, &source, &budget), first);
}

#[test]
fn a_release_syncs_its_directory_once_for_all_bodies() {
    /// Count the directory syncs of removals: a publication marks its own file first.
    #[derive(Default)]
    struct Removals {
        removing: AtomicBool,
        syncs: AtomicUsize,
    }
    impl Faults for Removals {
        fn before(&self, step: FsStep, _: &Path) -> io::Result<()> {
            match step {
                FsStep::Remove => self.removing.store(true, Ordering::SeqCst),
                FsStep::SyncDir if self.removing.load(Ordering::SeqCst) => {
                    self.syncs.fetch_add(1, Ordering::SeqCst);
                }
                _ => {}
            }
            Ok(())
        }
    }

    let root = test_root();
    let budget = AllocationBudget::new(1 << 25);
    let bodies: Vec<_> = (0..4)
        .map(|index| fixture_in(1024 + index, 2, &budget))
        .collect();
    let removals = Arc::new(Removals::default());
    let store = FileBodyStore::open_with_faults(
        root.path(),
        &bodies[0].1.instance(),
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        budget,
        removals.clone(),
    )
    .unwrap();
    let hashes: Vec<_> = bodies
        .iter()
        .map(|(body, source)| {
            store.put(&source.block_hash(), body).unwrap();
            source.block_hash()
        })
        .collect();
    store.release(2, &hashes).unwrap();
    assert!(store.stored().unwrap().is_empty());
    assert_eq!(
        removals.syncs.load(Ordering::SeqCst),
        1,
        "body reads wait for this lock, so it must not be held for a sync per body"
    );
}

#[test]
fn read_admission_waits_only_for_released_descriptors_of_its_own_name() {
    let root = test_root();
    let budget = AllocationBudget::new(1 << 25);
    let (kept, kept_source) = fixture_in(1025, 2, &budget);
    let (gone, gone_source) = fixture_in(2048, 2, &budget);
    let store = open(root.path(), &kept_source, &budget);
    store.put(&kept_source.block_hash(), &kept).unwrap();
    store.put(&gone_source.block_hash(), &gone).unwrap();
    let mut first = store.begin_read(gone_source.clone()).unwrap();
    let second = store.begin_read(gone_source.clone()).unwrap();
    store.release(2, &[gone_source.block_hash()]).unwrap();
    assert!(matches!(first.poll(&budget), Ok(BodyReadPoll::Absent)));
    assert!(matches!(
        store.begin_read(gone_source.clone()),
        Err(BodyReadError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock
    ));
    assert_eq!(restored(&store, &kept_source, &budget), kept);
    drop(second);
    let mut fresh = store.begin_read(gone_source.clone()).unwrap();
    assert!(matches!(fresh.poll(&budget), Ok(BodyReadPoll::Absent)));
    store.put(&gone_source.block_hash(), &gone).unwrap();
    assert_eq!(restored(&store, &gone_source, &budget), gone);
}

#[test]
fn pending_acquisition_observes_only_its_original_publication_release() {
    use crate::sumeragi::driver::acquisition::{StoredAcquisition, StoredProgress};

    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = open(root.path(), &source, &budget);
    let crypto = BlsCrypto::new();
    store.put(&source.block_hash(), &body).unwrap();
    let mut pending = StoredAcquisition::begin(&store, source.clone()).unwrap();
    let mut delayed = StoredAcquisition::begin(&store, source.clone()).unwrap();
    let charged = budget.reserved_bytes();
    budget.set_limit_bytes(charged);
    assert!(matches!(
        pending.poll(&budget, &crypto).unwrap(),
        StoredProgress::Pending(_)
    ));
    // Persistence releases exactly this superseded proposal between worker polls.
    store
        .release(source.height(), &[source.block_hash()])
        .unwrap();
    assert!(!store.retirement_authorized(source.height()));
    budget.set_limit_bytes(1 << 25);
    assert!(matches!(
        pending.poll(&budget, &crypto).unwrap(),
        StoredProgress::Absent
    ));
    // Unix permits republishing the same name while the old descriptor remains
    // open. On Windows its deletion can stay pending until the final handle closes.
    #[cfg(not(windows))]
    store.put(&source.block_hash(), &body).unwrap();
    assert!(matches!(
        delayed.poll(&budget, &crypto).unwrap(),
        StoredProgress::Absent
    ));
    #[cfg(windows)]
    store.put(&source.block_hash(), &body).unwrap();
    assert_eq!(restored(&store, &source, &budget), body);
    assert_eq!(budget.reserved_bytes(), charged);
}

// A Unix unlink makes the name absent even while the original descriptor is held.
#[cfg(unix)]
#[test]
fn release_of_an_already_absent_leaf_cannot_cancel_a_pending_read() {
    let root = test_root();
    let (body, source, budget) = fixture(1025);
    let store = open(root.path(), &source, &budget);
    store.put(&source.block_hash(), &body).unwrap();
    let mut read = store.begin_read(source.clone()).unwrap();
    let other = open(root.path(), &source, &budget);
    other
        .release(source.height(), &[source.block_hash()])
        .unwrap();
    store
        .release(source.height(), &[source.block_hash()])
        .unwrap();
    assert!(!store.retirement_authorized(source.height()));
    assert!(matches!(read.poll(&budget), Err(BodyReadError::Io(_))));
}

/// The lock-superseded release (§7.4 body durability) drops exactly the named bodies of one
/// unapplied height: the other bodies stay readable, a released body reads as absent, and a
/// repeated release or a release of an absent height succeeds.
#[test]
fn release_drops_only_the_named_bodies() {
    let root = test_root();
    let budget = AllocationBudget::new(1 << 25);
    let (kept, kept_source) = fixture_in(1025, 2, &budget);
    let (gone, gone_source) = fixture_in(2048, 2, &budget);
    let (later, later_source) = fixture_in(3000, 3, &budget);
    let store = open(root.path(), &kept_source, &budget);
    for (body, source) in [
        (&kept, &kept_source),
        (&gone, &gone_source),
        (&later, &later_source),
    ] {
        store.put(&source.block_hash(), body).unwrap();
    }
    let before = store.bytes().unwrap();
    let gone_bytes = fs::metadata(store.body_path(2, &gone_source.block_hash()))
        .unwrap()
        .len();
    store.release(2, &[gone_source.block_hash()]).unwrap();
    assert_eq!(store.bytes().unwrap(), before - gone_bytes);
    assert_eq!(store.heights().unwrap(), [2, 3]);
    let mut read = store.begin_read(gone_source.clone()).unwrap();
    assert!(
        matches!(read.poll(&budget), Ok(BodyReadPoll::Absent)),
        "a released body reads as absent, like a body never stored"
    );
    assert_eq!(restored(&store, &kept_source, &budget), kept);
    assert_eq!(restored(&store, &later_source, &budget), later);
    store.release(2, &[gone_source.block_hash()]).unwrap();
    store.release(9, &[later_source.block_hash()]).unwrap();
    assert_eq!(store.stored().unwrap().len(), 2);
}

#[test]
fn body_publication_refund_callbacks_reenter_only_after_both_original_locks_release() {
    for unwind in [false, true] {
        let root = test_root();
        let (body, source, budget) = fixture(1025);
        let original_reserved = budget.reserved_bytes();
        let original_limit = budget.limit_bytes();
        let faults = Arc::new(FailPublishedSync::default());
        let store = Arc::new(
            FileBodyStore::open_with_faults(
                root.path(),
                &source.instance(),
                Arc::new(BlsCrypto::new()),
                BodyLimits::default(),
                budget.clone(),
                faults.clone(),
            )
            .unwrap(),
        );
        faults.0.store(true, Ordering::SeqCst);
        assert!(store.put(&source.block_hash(), &body).is_err());
        let bytes = fs::read(store.body_path(source.height(), &source.block_hash())).unwrap();
        let charged = budget.reserved_bytes();
        assert!(charged > original_reserved);
        let mut registration = release_registration(&budget);
        let probe = RefundProbe::new(&store, unwind);
        let waker = Waker::from(probe.clone());
        budget.set_limit_bytes(budget.reserved_bytes());
        let AllocationRefusal::Capacity { release, .. } = budget.try_reserve_bytes(1).unwrap_err()
        else {
            panic!("exact original capacity refusal supplies the callback observation");
        };
        assert_eq!(
            registration.poll_wait(&release, &mut Context::from_waker(&waker)),
            Poll::Pending
        );
        faults.0.store(false, Ordering::SeqCst);
        let result = catch_unwind(AssertUnwindSafe(|| store.put(&source.block_hash(), &body)));
        if unwind {
            assert_eq!(
                result.unwrap_err().downcast_ref::<&'static str>(),
                Some(&PUBLICATION_UNWIND)
            );
        } else {
            result.unwrap().unwrap();
        }
        assert_eq!(
            probe.observed_bytes().unwrap(),
            u64::try_from(bytes.len()).unwrap()
        );
        assert!(store.pending_write.lock().is_none());
        assert_eq!(
            budget.reserved_bytes(),
            original_reserved + ReleaseRegistration::allocation_layout().size()
        );
        assert_eq!(
            registration.poll_wait(&release, &mut Context::from_waker(&waker)),
            Poll::Ready(())
        );
        assert_eq!(
            fs::read(store.body_path(source.height(), &source.block_hash())).unwrap(),
            bytes
        );
        budget.set_limit_bytes(original_limit);
        assert_eq!(restored(&store, &source, &budget), body);
        drop(registration);
        assert_eq!(budget.reserved_bytes(), original_reserved);
    }
}
