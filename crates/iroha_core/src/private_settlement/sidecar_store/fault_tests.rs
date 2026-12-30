//! Test-only cuts at the retained directory's actual mutation and sync calls.

use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    fs::File,
    io,
    ops::Deref,
    path::{Path, PathBuf},
};

use iroha_fs::{PrivateDirectory as NativeDirectory, PublishMode};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Event {
    OpenRoot(PathBuf),
    CreateChild(PathBuf),
    OpenLock(PathBuf),
    Publish(PathBuf),
    Remove(PathBuf),
    Sync(PathBuf),
    CleanStaging(PathBuf),
}

struct Cut {
    at: usize,
    events: Vec<Event>,
}

thread_local! {
    static CUT: RefCell<Option<Cut>> = const { RefCell::new(None) };
    /// The transition whose final flush fails, and the transitions flushed so far.
    static FLUSH: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
}

/// Fail the final flush of the `at`th transition on this test thread, after all its writes.
/// Returns the number of transitions that reached their flush.
pub(super) fn cut_flush<T>(at: usize, run: impl FnOnce() -> T) -> (T, usize) {
    assert!(at > 0);
    let previous = FLUSH.replace(Some((at, 0)));
    assert!(previous.is_none(), "nested sidecar flush cuts");
    let result = run();
    (result, FLUSH.take().unwrap().1)
}

pub(super) fn durable_commit<T, E>(
    work: impl FnOnce() -> Result<T, E>,
    flush_error: impl FnOnce(io::Error) -> E,
) -> Result<T, E> {
    let value = iroha_fs::durable_commit(work, |error| panic!("native flush failed: {error}"))?;
    if let Some((at, flushed)) = FLUSH.get() {
        FLUSH.set(Some((at, flushed + 1)));
        if at == flushed + 1 {
            return Err(flush_error(io::Error::other(
                "injected sidecar flush failure",
            )));
        }
    }
    Ok(value)
}

/// Fail the `at`th durable call on this test thread, before invoking the native method.
/// Choosing one past the expected sequence records the acknowledged operation.
pub(super) fn cut<T>(at: usize, run: impl FnOnce() -> T) -> (T, Vec<Event>) {
    assert!(at > 0);
    let previous = CUT.replace(Some(Cut {
        at,
        events: Vec::new(),
    }));
    assert!(previous.is_none(), "nested sidecar I/O cuts");
    let result = run();
    (result, CUT.take().unwrap().events)
}

fn before(event: impl FnOnce() -> Event) -> io::Result<()> {
    CUT.with_borrow_mut(|cut| {
        if let Some(cut) = cut {
            cut.events.push(event());
            if cut.at == cut.events.len() {
                return Err(io::Error::other("injected sidecar I/O failure"));
            }
        }
        Ok(())
    })
}

// All unmodified reads use the actual retained directory directly. Forward child
// opens as well so descendants continue to intercept their own durable methods.
#[derive(Debug)]
pub(super) struct PrivateDirectory(NativeDirectory);

impl Deref for PrivateDirectory {
    type Target = NativeDirectory;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl PrivateDirectory {
    pub(super) fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        NativeDirectory::open(path).map(Self)
    }

    pub(super) fn open_or_create(path: impl AsRef<Path>) -> io::Result<Self> {
        before(|| Event::OpenRoot(path.as_ref().to_owned()))?;
        NativeDirectory::open_or_create(path).map(Self)
    }

    pub(super) fn open_child(&self, name: impl AsRef<OsStr>) -> io::Result<Self> {
        self.0.open_child(name).map(Self)
    }

    pub(super) fn open_child_optional(&self, name: impl AsRef<OsStr>) -> io::Result<Option<Self>> {
        self.0
            .open_child_optional(name)
            .map(|child| child.map(Self))
    }

    pub(super) fn create_child(&self, name: impl AsRef<OsStr>) -> io::Result<Self> {
        before(|| Event::CreateChild(self.path().join(name.as_ref())))?;
        self.0.create_child(name).map(Self)
    }

    pub(super) fn open_ownership_lock(&self, name: impl AsRef<OsStr>) -> io::Result<File> {
        before(|| Event::OpenLock(self.path().join(name.as_ref())))?;
        self.0.open_ownership_lock(name)
    }

    pub(super) fn write_atomic_from_staging(
        &self,
        staging: &Self,
        name: impl AsRef<OsStr>,
        bytes: &[u8],
        mode: PublishMode,
    ) -> io::Result<()> {
        before(|| Event::Publish(self.path().join(name.as_ref())))?;
        self.0
            .write_atomic_from_staging(&staging.0, name, bytes, mode)
    }

    pub(super) fn remove_private(&self, name: impl AsRef<OsStr>) -> io::Result<bool> {
        before(|| Event::Remove(self.path().join(name.as_ref())))?;
        self.0.remove_private(name)
    }

    pub(super) fn sync(&self) -> io::Result<()> {
        before(|| Event::Sync(self.path().to_owned()))?;
        self.0.sync()
    }

    pub(super) fn reconcile_atomic_staging(
        &self,
        required: &[&str],
        maximum_required: usize,
        maximum_staged: usize,
        maximum_bytes: usize,
    ) -> io::Result<usize> {
        before(|| Event::CleanStaging(self.path().to_owned()))?;
        self.0
            .reconcile_atomic_staging(required, maximum_required, maximum_staged, maximum_bytes)
    }
}
