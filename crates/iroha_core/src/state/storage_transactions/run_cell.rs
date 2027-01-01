//! Publication custody of the committed history generation.
//!
//! One lock admits the only writer and a second, short one lends the committed
//! generation to readers. A preparation holds the first while it builds a
//! private successor; publication holds both. Readers clone one shared handle
//! and keep it for as long as they need the generation.
use super::{
    run_merge::Merging,
    runs::{Entries, List, RunList},
    *,
};
use concread::bptree::OwnedWriteError;
use iroha_allocation::release::{
    DeferredRelease, DeferredReleaseBatch, ReleaseGuard, ReleaseNotification, ReleaseWait,
};
use std::{marker::PhantomData, sync::atomic::AtomicBool};

type ListGuard<'a> = MutexGuard<'a, RawMutex, List>;

/// The committed generation, its single writer and its readers.
pub(super) struct Runs {
    // The generation the next successor must extend.
    writer: Mutex<List>,
    // Permanent, and set before the writer lock it describes is free again.
    writer_poisoned: AtomicBool,
    // The generation new readers take. No fallible work happens under this
    // lock, so it has no poison of its own.
    active: Mutex<List>,
    active_released: ReleaseNotification,
    // Process-local name of this cell. It never leaves memory.
    family: u64,
    /// The background merge, whose result only a later preparation may use.
    pub(super) merge: Mutex<Merging>,
}

impl Runs {
    pub(super) fn new(list: List, active_released: ReleaseNotification) -> Self {
        static NEXT_FAMILY: AtomicU64 = AtomicU64::new(0);
        Self {
            writer: Mutex::new(list.clone()),
            writer_poisoned: AtomicBool::new(false),
            active: Mutex::new(list),
            active_released,
            family: NEXT_FAMILY.fetch_add(1, Ordering::Relaxed),
            merge: Mutex::new(Merging::default()),
        }
    }

    /// Install a restored generation before this cell has any other user.
    pub(super) fn restore(&mut self, list: List) {
        *self.writer.get_mut() = list.clone();
        *self.active.get_mut() = list;
    }

    /// Observe the reader lock, independently of any writer.
    pub(super) fn observe_reader_release(&self) -> ReleaseWait {
        self.active_released.observe()
    }

    /// Custody for reader unlocks, to be dropped after every enclosing lock.
    pub(super) fn reader_release_batch(&self) -> DeferredReleaseBatch {
        self.active_released.deferred_batch()
    }

    /// Take the committed generation without waiting. The unlock is recorded in
    /// `releases`; contention records nothing. A batch of another cell is
    /// refused before the lock is tried.
    pub(super) fn try_read_retaining(
        &self,
        releases: &mut DeferredReleaseBatch,
    ) -> Result<Reader<'_>, OwnedWriteError> {
        if !self.active_released.owns_batch(releases) {
            return Err(OwnedWriteError::Changed);
        }
        let active = self.active.try_lock().ok_or(OwnedWriteError::Busy)?;
        let list = self
            .active_released
            .guard(active)
            .try_release_into(releases, |active| List::clone(&active))
            .unwrap_or_else(|_| unreachable!("original reader batch checked before acquisition"));
        Ok(Reader::new(list))
    }

    /// Read a generation retained from this same cell, current or not. No lock
    /// is taken and nothing is allocated.
    pub(super) fn read_predecessor(&self, cut: &Cut) -> Option<Reader<'_>> {
        (cut.family == self.family).then(|| Reader::new(cut.list.clone()))
    }

    /// Acquire the writer for a preparation. Only contention returns `None`:
    /// the caller must release a poisoned writer it acquired.
    pub(super) fn try_acquire_writer(&self) -> Option<Writer<'_>> {
        self.writer
            .try_lock()
            .map(|current| self.guard_writer(current, true))
    }

    fn guard_writer<'a>(&'a self, current: ListGuard<'a>, preparing: bool) -> Writer<'a> {
        Writer {
            current,
            poisoned: &self.writer_poisoned,
            armed: preparing && !std::thread::panicking(),
        }
    }

    /// Reacquire the writer for one unpublished successor. A successor of
    /// another cell and a contended lock are refused; the acquisition checks
    /// everything else, so its owner can release the lock in its own order.
    pub(super) fn try_acquire_owned_retained(
        &self,
        work: Work,
    ) -> Result<Acquisition<'_>, (Work, OwnedWriteError)> {
        if work.base.family != self.family {
            return Err((work, OwnedWriteError::Changed));
        }
        let Some(current) = self.writer.try_lock() else {
            return Err((work, OwnedWriteError::Busy));
        };
        Ok(Acquisition {
            writer: self.guard_writer(current, false),
            active: None,
            work,
            cell: self,
        })
    }

    /// Whether a preparation unwound while it held the writer.
    pub(super) fn is_poisoned(&self) -> bool {
        self.writer_poisoned.load(Ordering::Acquire)
    }
}

#[cfg(test)]
impl Runs {
    pub(super) fn acquire_writer(&self) -> Writer<'_> {
        self.guard_writer(self.writer.lock(), true)
    }

    pub(super) fn try_read(&self) -> Result<Reader<'_>, OwnedWriteError> {
        self.try_read_retaining(&mut self.reader_release_batch())
    }

    pub(super) fn read(&self) -> Reader<'_> {
        Reader::new(List::clone(&self.hold_reader()))
    }

    /// Hold the actual reader lock, as a publication does.
    pub(super) fn hold_reader(&self) -> ReleaseGuard<'_, ListGuard<'_>> {
        self.active_released.guard(self.active.lock())
    }

    /// Publish a fixture generation, returning the displaced one.
    pub(super) fn replace_for_tests(&self, next: List) -> List {
        let mut writer = self.acquire_writer();
        let mut active = self.hold_reader();
        *writer.current = next.clone();
        std::mem::replace(&mut **active, next)
    }
}

/// The acquired writer lock and the generation a successor must extend.
pub(super) struct Writer<'a> {
    current: ListGuard<'a>,
    poisoned: &'a AtomicBool,
    // A preparation poisons the writer when it unwinds. Publication custody
    // protects a finished successor and an unchanged list, and never does.
    armed: bool,
}

impl Writer<'_> {
    pub(super) fn current(&self) -> &List {
        &self.current
    }

    pub(super) fn is_poisoned(&self) -> bool {
        self.poisoned.load(Ordering::Acquire)
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        // The lock is a field, so it is still held here.
        if self.armed && std::thread::panicking() {
            self.poisoned.store(true, Ordering::Release);
        }
    }
}

/// One generation retained with the cell that committed it.
#[derive(Clone)]
pub(super) struct Cut {
    list: List,
    family: u64,
}

impl Cut {
    /// Whether both name the same generation of the same cell.
    #[cfg(test)]
    pub(super) fn matches(&self, other: &Self) -> bool {
        self.family == other.family && List::ptr_eq(&self.list, &other.list)
    }
}

/// A private successor and the exact generation it extends.
pub(super) struct Work {
    next: List,
    base: Cut,
}

impl Work {
    /// Bind `next` to the generation read under this cell's acquired writer.
    pub(super) fn new(cell: &Runs, base: List, next: List) -> Self {
        Self {
            next,
            base: Cut {
                list: base,
                family: cell.family,
            },
        }
    }

    pub(super) fn predecessor(&self) -> &Cut {
        &self.base
    }

    #[cfg(test)]
    pub(super) fn next(&self) -> &List {
        &self.next
    }
}

/// The writer lock held for one successor, from acquisition to publication.
pub(super) struct Acquisition<'a> {
    // Declared first: both locks are free before any generation is dropped.
    writer: Writer<'a>,
    active: Option<ReleaseGuard<'a, ListGuard<'a>>>,
    work: Work,
    cell: &'a Runs,
}

impl Acquisition<'_> {
    /// Check the writer and the predecessor. A refusal keeps the lock.
    pub(super) fn validate(&self) -> Result<(), OwnedWriteError> {
        if self.writer.is_poisoned() {
            return Err(OwnedWriteError::Poisoned);
        }
        if !List::ptr_eq(self.writer.current(), &self.work.base.list) {
            return Err(OwnedWriteError::Changed);
        }
        Ok(())
    }

    /// Hold off readers for the publication. Contention keeps the writer.
    pub(super) fn try_prepare(&mut self) -> Result<(), OwnedWriteError> {
        assert!(self.active.is_none(), "original writer prepares once");
        let active = self.cell.active.try_lock().ok_or(OwnedWriteError::Busy)?;
        // Installed before the checks, so an unwind releases it through here.
        let active = self.active.insert(self.cell.active_released.guard(active));
        assert!(List::ptr_eq(&self.work.base.list, self.writer.current()));
        assert!(List::ptr_eq(&self.work.base.list, active));
        Ok(())
    }

    /// Make the successor the committed generation and release both locks. The
    /// displaced handles and the reader notice stay with the caller.
    pub(super) fn publish(self) -> (Retired, DeferredRelease) {
        let Self {
            mut writer,
            active,
            work: Work { next, base },
            cell: _,
        } = self;
        let mut active = active.expect("prepared original reader lock");
        let extended = std::mem::replace(&mut *writer.current, next.clone());
        let lent = std::mem::replace(&mut **active, next);
        drop(writer);
        let ((), readers) = active.release_deferred(drop);
        (
            Retired {
                _generations: [extended, lent, base.list],
            },
            readers,
        )
    }

    /// Release both locks and return the unpublished successor unchanged.
    pub(super) fn abort(self) -> (Work, Option<DeferredRelease>) {
        let Self {
            writer,
            active,
            work,
            cell: _,
        } = self;
        let readers = active.map(|active| active.release_deferred(drop).1);
        drop(writer);
        (work, readers)
    }
}

/// Handles of the generation a publication replaced.
pub(super) struct Retired {
    _generations: [List; 3],
}

/// One committed generation. It stays readable after later publications.
#[derive(Clone)]
pub(super) struct Reader<'a> {
    list: List,
    cell: PhantomData<&'a Runs>,
}

impl Reader<'_> {
    fn new(list: List) -> Self {
        Self {
            list,
            cell: PhantomData,
        }
    }

    pub(super) fn list(&self) -> &RunList {
        &self.list
    }

    /// The generation itself, for a caller that outlives this borrow.
    pub(super) fn into_list(self) -> List {
        self.list
    }

    pub(super) fn get<Q>(&self, key: &Q) -> Option<Value>
    where
        Key: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.list.get(key)
    }

    /// Entries a complete visit reads at most; see [`RunList::promoted`].
    pub(super) fn len(&self) -> usize {
        self.list.promoted()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.list.runs().is_empty()
    }

    /// Every key once, ascending, with the height its newest run records.
    pub(super) fn iter(&self) -> Entries<'_> {
        self.list.entries()
    }
}

#[cfg(test)]
#[path = "run_cell_tests.rs"]
mod tests;
