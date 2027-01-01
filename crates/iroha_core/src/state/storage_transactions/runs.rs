//! Immutable sorted runs of committed entrypoint hashes.
//!
//! History is a list of runs, oldest first. A run is either one promoted block
//! tip, shared with the block that built it, or the merge of adjacent older
//! runs. The newest run holding a key decides its height, so readers get the
//! same answers before and after a merge.
use super::*;
use iroha_allocation::{AllocationRefusal, AllocationReservation, PrepaidBufferError};
use std::{cmp::Reverse, collections::BinaryHeap, sync::atomic::AtomicBool};

/// Entries a merge writes between two checks of its stop signal.
const STOP_INTERVAL: usize = 4_096;
/// Sorted queries searched together by one worker of a batched lookup.
const LOOKUP_CHUNK: usize = 1_024;

/// Commit heights of one merged run, in the order of its keys.
enum Heights {
    /// Distance from the run's lowest height: four bytes for each key.
    Offsets(ChargedBuffer<u32>),
    /// Complete heights, when the run spans more heights than `u32` can count.
    Full(ChargedBuffer<Value>),
}

/// Ascending unique keys merged from adjacent runs or restored from a snapshot.
pub(super) struct MergedRun {
    keys: ChargedBuffer<Key>,
    heights: Heights,
    lowest: Value,
    highest: Value,
    /// Entries promoted into this run, counting a repeated key every time.
    promoted: usize,
}

type Merged = Shared<MergedRun, AllocationCharge>;

/// One immutable run. Cloning shares its original allocation and charge.
#[derive(Clone)]
pub(super) enum Run {
    /// A promoted block tip: the sorted keys of one height.
    Tip(Tip),
    /// Several heights in one ascending sequence.
    Merged(Merged),
}

impl Run {
    pub(super) fn keys(&self) -> &[Key] {
        match self {
            Self::Tip(tip) => tip.transactions.0.as_slice(),
            Self::Merged(run) => run.keys.as_slice(),
        }
    }

    fn height(&self, index: usize) -> Value {
        match self {
            Self::Tip(tip) => tip.height,
            Self::Merged(run) => match &run.heights {
                Heights::Offsets(offsets) => usize::try_from(offsets.as_slice()[index])
                    .ok()
                    .and_then(|offset| run.lowest.checked_add(offset))
                    .expect("offset inside the recorded height span"),
                Heights::Full(heights) => heights.as_slice()[index],
            },
        }
    }

    pub(super) fn lowest(&self) -> Value {
        match self {
            Self::Tip(tip) => tip.height,
            Self::Merged(run) => run.lowest,
        }
    }

    pub(super) fn highest(&self) -> Value {
        match self {
            Self::Tip(tip) => tip.height,
            Self::Merged(run) => run.highest,
        }
    }

    /// Entries promoted into this run. Merging never changes the total.
    pub(super) fn promoted(&self) -> usize {
        match self {
            Self::Tip(tip) => tip.transactions.len(),
            Self::Merged(run) => run.promoted,
        }
    }

    /// Whether both handles share one original allocation.
    pub(super) fn ptr_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Tip(left), Self::Tip(right)) => Tip::ptr_eq(left, right),
            (Self::Merged(left), Self::Merged(right)) => Merged::ptr_eq(left, right),
            _ => false,
        }
    }

    /// Bytes this run holds in the original pool.
    fn charged_bytes(&self) -> usize {
        match self {
            Self::Tip(tip) => tip_bytes(tip),
            Self::Merged(run) => {
                let heights = match &run.heights {
                    Heights::Offsets(offsets) => buffer_bytes::<u32>(offsets.capacity()),
                    Heights::Full(heights) => buffer_bytes::<Value>(heights.capacity()),
                };
                Merged::layout()
                    .size()
                    .saturating_add(buffer_bytes::<Key>(run.keys.capacity()))
                    .saturating_add(heights)
            }
        }
    }

    fn get<Q>(&self, key: &Q) -> Option<Value>
    where
        Key: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.keys()
            .binary_search_by(|candidate| candidate.borrow().cmp(key))
            .ok()
            .map(|index| self.height(index))
    }
}

fn buffer_bytes<T>(capacity: usize) -> usize {
    size_of::<T>().saturating_mul(capacity)
}

/// Bytes one block tip holds in the original pool.
pub(super) fn tip_bytes(tip: &Tip) -> usize {
    Tip::layout()
        .size()
        .saturating_add(buffer_bytes::<Key>(tip.transactions.0.capacity()))
}

/// Every run of one committed or prepared history generation, oldest first.
pub(super) struct RunList {
    runs: ChargedBuffer<Run>,
    promoted: usize,
}

/// One immutable history generation. Cloning allocates nothing.
pub(super) type List = Shared<RunList, AllocationCharge>;

impl RunList {
    pub(super) fn runs(&self) -> &[Run] {
        self.runs.as_slice()
    }

    /// Entries promoted into this generation, counting a repeated key every
    /// time. It bounds the entries a complete visit reads and is the same
    /// before and after a merge.
    pub(super) fn promoted(&self) -> usize {
        self.promoted
    }

    /// Bytes this generation holds in the original pool, with all of its runs.
    pub(super) fn charged_bytes(&self) -> usize {
        self.runs().iter().map(Run::charged_bytes).fold(
            List::layout()
                .size()
                .saturating_add(buffer_bytes::<Run>(self.runs.capacity())),
            usize::saturating_add,
        )
    }

    /// The height recorded for `key` by the newest run holding it.
    pub(super) fn get<Q>(&self, key: &Q) -> Option<Value>
    where
        Key: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.runs().iter().rev().find_map(|run| run.get(key))
    }

    /// Every key once, ascending, with the height its newest run records.
    pub(super) fn entries(&self) -> Entries<'_> {
        Entries::new(self.runs())
    }

    /// Answer ascending `queries` as [`Self::get`] would answer each of them.
    /// They are a part of one batch of `batch` queries.
    fn locate(&self, queries: &[(Key, usize)], batch: usize, found: &mut [Option<Value>]) {
        for run in self.runs().iter().rev() {
            let keys = run.keys();
            let step = spacing(keys, batch);
            let mut at = 0;
            for ((key, _), found) in queries.iter().zip(found.iter_mut()) {
                if found.is_some() {
                    continue;
                }
                at = lower_bound_from(keys, at, step, key);
                match keys.get(at) {
                    Some(candidate) if candidate == key => *found = Some(run.height(at)),
                    Some(_) => {}
                    None => break,
                }
            }
        }
    }
}

/// Distance between neighbours when a batch of queries is spread evenly over
/// `keys`. Only the two lengths decide it.
fn spacing(keys: &[Key], batch: usize) -> usize {
    (keys.len() / batch.max(1)).max(1)
}

/// First index at or after `from` whose key is not below `key`, when every
/// earlier key is.
///
/// Galloping from a first `step` of at least one, then binary search, takes at
/// most `log2(step) + 2 * log2(distance / step + 1) + 3` comparisons. The
/// distances of one ascending batch add up to at most the length of the run, so
/// with the step of [`spacing`] a batch takes at most `log2(step) + 5` for each
/// query on average, whatever the keys are. Nothing is estimated from their
/// values, so ground hashes cannot make a search longer.
fn lower_bound_from(keys: &[Key], from: usize, step: usize, key: &Key) -> usize {
    let mut low = from;
    let mut step = step;
    while keys
        .get(low + (step - 1))
        .is_some_and(|candidate| candidate < key)
    {
        low += step;
        step *= 2;
    }
    let high = keys.len().min(low + (step - 1));
    low + keys[low..high].partition_point(|candidate| candidate < key)
}

/// Look up every key at the cut of `latest`, in input order.
///
/// Each answer is the one [`membership_at_cut`] gives for that key alone. The
/// pool only divides the sorted queries; it cannot change an answer.
pub(super) fn heights_at_cut(
    latest: &BlockInfo,
    history: &RunList,
    keys: &[Key],
    pool: Option<&rayon::ThreadPool>,
) -> Vec<Option<Value>> {
    let search = |queries: &[(Key, usize)], found: &mut [Option<Value>]| {
        history.locate(queries, keys.len(), found);
        for height in found.iter_mut() {
            *height = height.filter(|height| *height < latest.height);
        }
        let tip = latest.transactions.0.as_slice();
        let step = spacing(tip, keys.len());
        let mut at = 0;
        for ((key, _), height) in queries.iter().zip(found) {
            at = lower_bound_from(tip, at, step, key);
            if tip.get(at) == Some(key) {
                *height = Some(latest.height);
            }
        }
    };
    let mut queries: Vec<(Key, usize)> = keys
        .iter()
        .enumerate()
        .map(|(index, key)| (*key, index))
        .collect();
    let mut found: Vec<Option<Value>> = vec![None; keys.len()];
    let pool = pool.filter(|pool| keys.len() > LOOKUP_CHUNK && pool.current_num_threads() > 1);
    if let Some(pool) = pool {
        pool.install(|| {
            use rayon::prelude::*;
            queries.par_sort_unstable();
            queries
                .par_chunks(LOOKUP_CHUNK)
                .zip(found.par_chunks_mut(LOOKUP_CHUNK))
                .for_each(|(queries, found)| search(queries, found));
        });
    } else {
        queries.sort_unstable();
        search(&queries, &mut found);
    }
    let mut heights = vec![None; keys.len()];
    for ((_, index), height) in queries.iter().zip(found) {
        heights[*index] = height;
    }
    heights
}

/// The next unread entry of one run. Equal keys put the newest run first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Head<'a> {
    key: &'a Key,
    /// Zero for the newest run.
    age: usize,
    index: usize,
}

/// Ordered union of adjacent runs: each key once, from its newest run.
pub(super) struct Entries<'a> {
    runs: &'a [Run],
    heads: BinaryHeap<Reverse<Head<'a>>>,
}

impl<'a> Entries<'a> {
    fn new(runs: &'a [Run]) -> Self {
        Self {
            runs,
            heads: runs
                .iter()
                .rev()
                .enumerate()
                .filter_map(|(age, run)| {
                    let key = run.keys().first()?;
                    Some(Reverse(Head { key, age, index: 0 }))
                })
                .collect(),
        }
    }

    fn run(&self, age: usize) -> &'a Run {
        &self.runs[self.runs.len() - 1 - age]
    }

    /// Take the lowest unread entry and move its run to the following one.
    fn take_lowest(&mut self) -> Option<Head<'a>> {
        let Reverse(lowest) = *self.heads.peek()?;
        let index = lowest.index + 1;
        let next = self.run(lowest.age).keys().get(index);
        let mut top = self.heads.peek_mut()?;
        if let Some(key) = next {
            // Replacing the head restores the heap order once, on drop.
            *top = Reverse(Head {
                key,
                age: lowest.age,
                index,
            });
        } else {
            std::collections::binary_heap::PeekMut::pop(top);
        }
        Some(lowest)
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = (&'a Key, Value);

    fn next(&mut self) -> Option<Self::Item> {
        let newest = self.take_lowest()?;
        while self
            .heads
            .peek()
            .is_some_and(|Reverse(older)| older.key == newest.key)
        {
            self.take_lowest();
        }
        Some((newest.key, self.run(newest.age).height(newest.index)))
    }
}

/// Take one exact shared shell from an already admitted reservation.
pub(super) fn funded_shell<T>(
    reservation: &mut AllocationReservation,
) -> Result<Reserved<T, AllocationCharge>, MembershipAdmissionError> {
    let charge = reservation
        .try_split(Reserved::<T, AllocationCharge>::layout())
        .expect("complete shell layout was admitted");
    Reserved::try_new(charge).map_err(|(_charge, error)| MembershipAdmissionError::Allocator {
        requested_bytes: error.layout().size(),
    })
}

/// Take one exact buffer from an already admitted reservation.
pub(in crate::state) fn funded_buffer<T>(
    capacity: usize,
    reservation: &mut AllocationReservation,
) -> Result<ChargedBuffer<T>, MembershipAdmissionError> {
    ChargedBuffer::from_reservation(capacity, reservation).map_err(|error| match error {
        PrepaidBufferError::Allocation(error) => error.into(),
        PrepaidBufferError::Reservation(_) => {
            unreachable!("complete buffer layout was admitted")
        }
    })
}

/// Exact allocation of `capacity` values, or the original overflow refusal.
pub(in crate::state) fn array_layout<T>(
    capacity: usize,
) -> Result<Layout, MembershipAdmissionError> {
    Layout::array::<T>(capacity)
        .map_err(|_| MembershipAdmissionError::Capacity(AllocationRefusal::DemandOverflow))
}

/// Exact allocations of a generation that names `count` runs.
pub(super) fn list_layouts(count: usize) -> Result<[Layout; 2], MembershipAdmissionError> {
    Ok([List::layout(), array_layout::<Run>(count)?])
}

/// Build a generation naming at most `count` runs from its admitted layouts.
pub(super) fn build_list(
    count: usize,
    runs: impl IntoIterator<Item = Run>,
    reservation: &mut AllocationReservation,
) -> Result<List, MembershipAdmissionError> {
    let shell = funded_shell::<RunList>(reservation)?;
    let mut listed = funded_buffer(count, reservation)?;
    let mut promoted = 0_usize;
    for run in runs {
        promoted = promoted.saturating_add(run.promoted());
        listed.push_reserved(run);
    }
    Ok(shell.initialize(RunList {
        runs: listed,
        promoted,
    }))
}

/// A merged run whose allocations are prepaid and which one owner still fills.
pub(super) struct RunBuilder {
    shell: Reserved<MergedRun, AllocationCharge>,
    run: MergedRun,
}

impl RunBuilder {
    /// Admit the complete run before allocating any part of it.
    pub(super) fn try_new(
        budget: &AllocationBudget,
        capacity: usize,
        lowest: Value,
        highest: Value,
    ) -> Result<Self, MembershipAdmissionError> {
        let narrow = highest
            .get()
            .checked_sub(lowest.get())
            .is_some_and(|span| u32::try_from(span).is_ok());
        let heights = if narrow {
            array_layout::<u32>(capacity)?
        } else {
            array_layout::<Value>(capacity)?
        };
        let mut reservation = budget
            .try_reserve_layouts([Merged::layout(), array_layout::<Key>(capacity)?, heights])
            .map_err(MembershipAdmissionError::Capacity)?;
        Ok(Self {
            shell: funded_shell(&mut reservation)?,
            run: MergedRun {
                keys: funded_buffer(capacity, &mut reservation)?,
                heights: if narrow {
                    Heights::Offsets(funded_buffer(capacity, &mut reservation)?)
                } else {
                    Heights::Full(funded_buffer(capacity, &mut reservation)?)
                },
                lowest,
                highest,
                promoted: 0,
            },
        })
    }

    /// Append the next entry. Its key must be above every earlier one.
    pub(super) fn push(&mut self, key: Key, height: Value) {
        debug_assert!(
            self.run
                .keys
                .as_slice()
                .last()
                .is_none_or(|last| *last < key)
        );
        let offset = height.get().checked_sub(self.run.lowest.get());
        match &mut self.run.heights {
            Heights::Offsets(offsets) => offsets.push_reserved(
                offset
                    .and_then(|offset| u32::try_from(offset).ok())
                    .expect("height inside the admitted span"),
            ),
            Heights::Full(heights) => heights.push_reserved(height),
        }
        self.run.keys.push_reserved(key);
    }

    /// Finish the run, which stands for `promoted` original entries.
    pub(super) fn finish(self, promoted: usize) -> Run {
        let Self { shell, mut run } = self;
        run.promoted = promoted;
        Run::Merged(shell.initialize(run))
    }
}

/// Build one run from ascending rows with distinct keys, or none without rows.
pub(super) fn run_from_rows(
    budget: &AllocationBudget,
    rows: &[(Key, Value)],
) -> Result<Option<Run>, MembershipAdmissionError> {
    let heights = || rows.iter().map(|(_, height)| *height);
    let (Some(lowest), Some(highest)) = (heights().min(), heights().max()) else {
        return Ok(None);
    };
    let mut run = RunBuilder::try_new(budget, rows.len(), lowest, highest)?;
    for (key, height) in rows {
        run.push(*key, *height);
    }
    Ok(Some(run.finish(rows.len())))
}

/// Write the ordered union of adjacent runs. Returns whether it is complete.
pub(super) fn merge_runs(runs: &[Run], into: &mut RunBuilder, stopped: &AtomicBool) -> bool {
    for (written, (key, height)) in Entries::new(runs).enumerate() {
        if written.is_multiple_of(STOP_INTERVAL) && stopped.load(Ordering::Relaxed) {
            return false;
        }
        into.push(*key, height);
    }
    true
}

#[cfg(test)]
#[path = "runs_tests.rs"]
mod tests;
