//! Background merging of adjacent history runs.
//!
//! A merge only makes later lookups shorter. Its whole output is charged to the
//! original pool before the worker starts, and the committed generation keeps
//! its inputs until an ordinary preparation installs the output.
//!
//! Until then an admission that finds the pool full takes the merge back and is
//! repeated. Afterwards nothing can take it back: both the output and its inputs
//! stay charged until the block that installed it is published. That block needs
//! no more bytes of this pool. It admitted its carrier source and its tip before
//! the preparation, and its successor with the installation. Whether a merge is
//! refused, stopped, late or unwinds therefore never decides whether a block
//! executes, is appended or is published.
use super::{
    run_cell::Runs,
    runs::{List, Run, RunBuilder, RunList, merge_runs},
    *,
};
use std::{
    ops::Range,
    sync::{Arc, atomic::AtomicBool},
    thread::JoinHandle,
};

/// Most entries of one merged run: 64 full blocks of 20,000 payments. Its keys
/// and heights take 46 MB while the inputs are still in use.
const MAX_MERGED_ENTRIES: usize = 1_280_000;
/// Most runs read by one merge.
const MAX_MERGED_RUNS: usize = 64;
/// Fewer small runs than this are left alone: searching them is cheap.
const RESTING_RUNS: usize = 8;
/// Bytes one merged entry takes: its key and its height offset.
const MERGED_ENTRY_BYTES: usize = size_of::<Key>() + size_of::<u32>();

/// The background merge of one history, and whether another one may start.
#[derive(Default)]
pub(super) struct Merging {
    /// The merge that is running or whose output may still be installed.
    pending: Option<Merge>,
    /// Admissions being repeated with the bytes of a merge they took back.
    reclaims: usize,
    /// A merge of this history unwound. The next one would read the same runs,
    /// so none starts again while this process holds the history.
    panicked: bool,
}

impl Merging {
    fn record_panic(&mut self) {
        if !std::mem::replace(&mut self.panicked, true) {
            iroha_logger::error!(
                "a membership history merge panicked; its input runs stay in use and no other \
                 merge starts before a restart, so lookups get slower with every block"
            );
        }
    }
}

/// Keeps new merges from starting while one admission is repeated, so that none
/// takes the bytes this admission took back.
pub(super) struct Reclaimed<'a> {
    cell: &'a Runs,
}

impl Drop for Reclaimed<'_> {
    fn drop(&mut self) {
        self.cell.merge.lock().reclaims -= 1;
    }
}

/// Choose the runs to merge, given the entries of each run, oldest first.
///
/// Only the newest runs that fit `limit` together are considered. The merge
/// starts at the oldest of them that is not larger than all newer ones
/// together, so every older run left there is larger than everything after it
/// and their number stays logarithmic in `limit`.
fn plan(entries: &[usize], limit: usize) -> Option<Range<usize>> {
    let mut start = entries.len();
    let mut total = 0_usize;
    while start > 0 && entries.len() - start < MAX_MERGED_RUNS {
        let Some(grown) = total
            .checked_add(entries[start - 1])
            .filter(|grown| *grown <= limit)
        else {
            break;
        };
        total = grown;
        start -= 1;
    }
    let runs = entries.len() - start;
    if runs < 2 || (runs < RESTING_RUNS && total < limit / 4) {
        return None;
    }
    let mut newer = total;
    (start..entries.len() - 1)
        .find(|index| {
            newer -= entries[*index];
            entries[*index] <= newer
        })
        .map(|first| first..entries.len())
}

/// The adjacent runs of `current` to merge next, if any.
fn next_inputs(budget: &AllocationBudget, current: &RunList) -> Option<Range<usize>> {
    // At most half of the free bytes: the next blocks need the others.
    let free = budget.limit_bytes().saturating_sub(budget.reserved_bytes());
    let limit = MAX_MERGED_ENTRIES.min(free / 2 / MERGED_ENTRY_BYTES);
    let sizes: Vec<usize> = current.runs().iter().map(|run| run.keys().len()).collect();
    plan(&sizes, limit)
}

/// One merge of adjacent runs, from its prepaid output to its installed run.
pub(super) struct Merge {
    // The generation naming the inputs. Kept here, so the worker never drops
    // the last handle of a run and no refund notice runs on its thread.
    source: List,
    inputs: Range<usize>,
    stopped: Arc<AtomicBool>,
    // Whether the output is complete, or nothing when the merge unwound.
    worker: Option<JoinHandle<(RunBuilder, Option<bool>)>>,
    output: Option<Run>,
    panicked: bool,
}

impl Merge {
    /// Prepay and start the merge of `inputs`, or leave the runs as they are.
    fn start(
        budget: &AllocationBudget,
        source: List,
        inputs: Range<usize>,
        work: impl FnOnce(&[Run], &mut RunBuilder, &AtomicBool) -> bool + Send + 'static,
    ) -> Option<Self> {
        let runs = &source.runs()[inputs.clone()];
        let mut output = RunBuilder::try_new(
            budget,
            runs.iter().map(|run| run.keys().len()).sum(),
            runs.iter().map(Run::lowest).min()?,
            runs.iter().map(Run::highest).max()?,
        )
        .ok()?;
        let stopped = Arc::new(AtomicBool::new(false));
        let worker = std::thread::Builder::new()
            .name("history-merge".to_owned())
            .spawn({
                let source = source.clone();
                let inputs = inputs.clone();
                let stopped = Arc::clone(&stopped);
                move || {
                    // A panic here loses only this merge, so it must not stop
                    // the node. The output leaves the worker either way: its
                    // bytes are returned by the thread that joins it.
                    let complete = iroha_panic_hook::catch_unwind_suppressed(|| {
                        work(&source.runs()[inputs], &mut output, &stopped)
                    })
                    .ok();
                    (output, complete)
                }
            });
        match worker {
            Ok(worker) => Some(Self {
                source,
                inputs,
                stopped,
                worker: Some(worker),
                output: None,
                panicked: false,
            }),
            Err(error) => {
                iroha_logger::warn!(?error, "membership history merge could not start");
                None
            }
        }
    }

    /// Take the output of a worker that has finished; never wait for one.
    fn poll(&mut self) -> Option<&Run> {
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            self.join();
        }
        self.output.as_ref()
    }

    fn join(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        match worker.join() {
            Ok((output, Some(true))) => {
                let promoted = self
                    .inputs()
                    .iter()
                    .map(Run::promoted)
                    .fold(0, usize::saturating_add);
                self.output = Some(output.finish(promoted));
            }
            // Only a merge that is being given up is told to stop.
            Ok((_, Some(false))) => {}
            Ok((_, None)) | Err(_) => self.panicked = true,
        }
    }

    /// Stop the worker and wait for it. Reports whether it unwound.
    fn stop(&mut self) -> bool {
        // The worker checks this signal every few thousand entries.
        self.stopped.store(true, Ordering::Relaxed);
        self.join();
        self.panicked
    }

    fn inputs(&self) -> &[Run] {
        &self.source.runs()[self.inputs.clone()]
    }

    /// Whether `current` still names exactly these inputs in their places.
    /// Runs are only added at the newest end, so the places do not move.
    fn applies_to(&self, current: &RunList) -> bool {
        current.runs().get(self.inputs.clone()).is_some_and(|runs| {
            runs.iter()
                .zip(self.inputs())
                .all(|(run, input)| run.ptr_eq(input))
        })
    }

    /// The finished run and the places it takes in `current`.
    fn replacement(&mut self, current: &RunList) -> Option<(Range<usize>, Run)> {
        let output = self.poll()?.clone();
        self.applies_to(current)
            .then(|| (self.inputs.clone(), output))
    }
}

impl Drop for Merge {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Runs {
    /// The finished merge that a successor of `current` may install. It stays
    /// available until that successor is published, so an abandoned
    /// preparation loses nothing.
    pub(super) fn merged_runs(&self, current: &RunList) -> Option<(Range<usize>, Run)> {
        self.merge.lock().pending.as_mut()?.replacement(current)
    }

    /// Give up the merge, if there is one, and every byte only it holds. A
    /// running worker is stopped and joined first. No other merge starts until
    /// the caller drops the returned guard.
    pub(super) fn reclaim_merge(&self) -> Option<Reclaimed<'_>> {
        let mut merge = {
            let mut merging = self.merge.lock();
            let merge = merging.pending.take()?;
            merging.reclaims += 1;
            merge
        };
        let reclaimed = Reclaimed { cell: self };
        if merge.stop() {
            self.merge.lock().record_panic();
        }
        Some(reclaimed)
    }

    /// Drop a merge that is installed or can no longer be, then start the next
    /// one if the committed generation needs it. None starts after one unwound,
    /// or while an admission repeats with bytes it took back; the publication
    /// of a later block schedules again.
    pub(super) fn schedule_merge(
        &self,
        budget: &AllocationBudget,
        work: impl FnOnce(&[Run], &mut RunBuilder, &AtomicBool) -> bool + Send + 'static,
    ) {
        let current = {
            let mut releases = self.reader_release_batch();
            match self.try_read_retaining(&mut releases) {
                Ok(reader) => reader.into_list(),
                // A reader or a publication holds the lock for an instant. The
                // next publication schedules the merge.
                Err(_) => return,
            }
        };
        let mut merging = self.merge.lock();
        if let Some(pending) = merging.pending.as_mut() {
            pending.poll();
            if !pending.panicked && pending.applies_to(&current) {
                return;
            }
            if pending.stop() {
                merging.record_panic();
            }
            merging.pending = None;
        }
        if merging.panicked || merging.reclaims != 0 {
            return;
        }
        merging.pending = next_inputs(budget, &current)
            .and_then(|inputs| Merge::start(budget, current, inputs, work));
    }
}

impl TransactionsStorage {
    /// Start the next background merge after a publication. The caller holds no
    /// publication fence, and the block it published does not wait for this.
    pub(in crate::state) fn schedule_history_merge(&self) {
        self.budget.with_deferred_refund_notifications(|_| {
            self.blocks.schedule_merge(&self.budget, merge_runs);
        });
    }

    /// Run one admission of a block start from the original pool. If the pool
    /// is full while a merge that is not installed yet holds some of it, the
    /// merge gives way and the admission is repeated once. A merge therefore
    /// never causes the refusal; bytes that a prepared block still holds can.
    pub(in crate::state) fn admit_before_merge<R, E>(
        &self,
        admit: impl FnMut() -> Result<R, E>,
        is_full: impl Fn(&E) -> bool,
    ) -> Result<R, E> {
        admit_before_merge(&self.budget, &self.blocks, admit, is_full)
    }
}

/// [`TransactionsStorage::admit_before_merge`] for an owner of its parts.
pub(super) fn admit_before_merge<R, E>(
    budget: &AllocationBudget,
    blocks: &Runs,
    mut admit: impl FnMut() -> Result<R, E>,
    is_full: impl Fn(&E) -> bool,
) -> Result<R, E> {
    budget.with_deferred_refund_notifications(|_| match admit() {
        Err(error) if is_full(&error) => match blocks.reclaim_merge() {
            Some(_reclaimed) => admit(),
            None => Err(error),
        },
        result => result,
    })
}

/// Whether the original pool refused only for want of free bytes.
pub(in crate::state) fn is_pool_full(error: &MembershipAdmissionError) -> bool {
    matches!(
        error,
        MembershipAdmissionError::Capacity(iroha_allocation::AllocationRefusal::Capacity { .. })
    )
}

#[cfg(test)]
#[path = "run_merge_tests.rs"]
mod tests;
