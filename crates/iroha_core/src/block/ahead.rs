//! Work on a proposal that the pipeline pool starts before State needs its results.
//!
//! The batches own their inputs because the block moves through validation meanwhile. They
//! read no State and decide nothing: State still reads every verdict where it always did.
//! State can also finish the work alone, so it never waits for a job that has not started.

use std::{
    any::Any,
    ops::Range,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError},
};

use iroha_allocation::{AllocationBudget, AllocationReservation, ChargedBuffer};
use iroha_crypto::{Algorithm, Ed25519EquationEvidence, HashOf};
use iroha_data_model::transaction::{
    AuthorizingKeys, SignedTransaction, signed::TransactionPayload,
};
use rayon::prelude::*;

/// Independent batches over owned inputs, each publishing its results in place.
pub(crate) trait Batches: Send + Sync + 'static {
    /// The number of batches. They are claimed in ascending order, each at most once.
    fn count(&self) -> usize;
    /// Complete one batch without waiting for any other.
    fn run(&self, batch: usize);
}

/// The one record of which batches are claimed.
struct Progress<W> {
    /// Taken when the owner lets go, so a job still queued in the pool holds no input.
    work: Option<Arc<W>>,
    /// The next batch to claim.
    next: usize,
    /// Batches running now, at most one per job and one on State.
    running: Vec<usize>,
    /// The first panic, held until State asks for the results.
    panic: Option<Box<dyn Any + Send>>,
}

/// State and the pool jobs share only this.
struct Shared<W> {
    progress: Mutex<Progress<W>>,
    changed: Condvar,
}

impl<W: Batches> Shared<W> {
    /// No batch runs under this lock, so a poisoned guard still holds a complete record.
    fn lock(&self) -> MutexGuard<'_, Progress<W>> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Claim and run the next batch below `end`. Returns false if none is left to claim.
    fn run_next(&self, end: usize) -> bool {
        let (work, batch) = {
            let mut progress = self.lock();
            let batch = progress.next;
            let Some(work) = progress
                .work
                .as_ref()
                .filter(|work| batch < work.count().min(end))
                .map(Arc::clone)
            else {
                return false;
            };
            progress.next += 1;
            progress.running.push(batch);
            (work, batch)
        };
        // Rayon aborts the process on a panic in a detached job. Keep it for State instead,
        // whose recovery boundary is the one that has to see it.
        let result = catch_unwind(AssertUnwindSafe(|| work.run(batch)));
        // Before the batch is reported complete, so its owner can then retire every input.
        drop(work);
        let mut progress = self.lock();
        progress.running.retain(|&other| other != batch);
        if let Err(panic) = result {
            progress.panic.get_or_insert(panic);
            progress.next = usize::MAX;
        }
        drop(progress);
        self.changed.notify_all();
        true
    }

    /// Wait for the running batches below `end`. Each is pure computation on its own thread.
    fn wait<'a>(
        &self,
        mut progress: MutexGuard<'a, Progress<W>>,
        end: usize,
    ) -> MutexGuard<'a, Progress<W>> {
        while progress.running.iter().any(|&batch| batch < end) {
            progress = self
                .changed
                .wait(progress)
                .unwrap_or_else(PoisonError::into_inner);
        }
        progress
    }
}

/// The owner's side of work started ahead. Dropping it cancels every batch not yet running.
pub(crate) struct Ahead<W: Batches>(Arc<Shared<W>>);

impl<W: Batches> std::fmt::Debug for Ahead<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ahead").finish_non_exhaustive()
    }
}

impl<W: Batches> Ahead<W> {
    /// Queue at most one job per worker over `work`.
    pub(crate) fn start(pool: &rayon::ThreadPool, work: Arc<W>) -> Self {
        let jobs = pool.current_num_threads().min(work.count());
        let shared = Arc::new(Shared {
            progress: Mutex::new(Progress {
                work: Some(work),
                next: 0,
                running: Vec::with_capacity(jobs + 1),
                panic: None,
            }),
            changed: Condvar::new(),
        });
        for _ in 0..jobs {
            let shared = Arc::clone(&shared);
            pool.spawn(move || Self::job(shared));
        }
        Self(shared)
    }

    /// Run one batch and queue this job again.
    ///
    /// A worker looks at its own queue, then at the other workers' and only then at what State
    /// submitted. Yielding may therefore run one batch of each other queued job before it
    /// serves State's request, but never the rest of this work. Queueing again, rather than
    /// looping, gives the same bound to a parallel call that picked this job up while waiting.
    fn job(shared: Arc<Shared<W>>) {
        if shared.run_next(usize::MAX) {
            let _ = rayon::yield_now();
            rayon::spawn(move || Self::job(shared));
        }
    }

    /// Complete every batch below `end`, helping with those not yet claimed.
    ///
    /// # Panics
    /// Resumes the first panic of any batch on this thread.
    pub(crate) fn finish(&self, end: usize) {
        while self.0.run_next(end) {}
        let mut progress = self.0.wait(self.0.lock(), end);
        if let Some(panic) = progress.panic.take() {
            drop(progress);
            resume_unwind(panic);
        }
    }

    /// Complete every batch and return the finished work.
    fn into_finished(self) -> Arc<W> {
        self.finish(usize::MAX);
        let progress = self.0.lock();
        Arc::clone(progress.work.as_ref().expect("only the owner takes it"))
    }
}

impl<W: Batches> Drop for Ahead<W> {
    /// Wait only for the batches already running, then retire the inputs on this thread.
    /// A held panic is never raised here: whoever abandons the work already has the earlier
    /// outcome that the serial order would have returned before reaching it. The process's
    /// panic hook has already seen it on the worker, so a daemon that stops on any panic also
    /// stops for this one. A panic in pure computation is a defect in either case.
    fn drop(&mut self) {
        let mut progress = self.0.lock();
        let work = progress.work.take();
        drop(self.0.wait(progress, usize::MAX));
        drop(work);
    }
}

/// The fewest equations of a batch, except the last. A batch stays below three times as many,
/// so that a worker soon looks for State's requests again, and a repeated key still gets the
/// widest table, which takes 64 equations to repay.
const EQUATIONS: usize = 64;

/// Memory for the equations of every proposal that this process holds at once: their terms,
/// batches and proofs. A proposal that does not fit starts none and loses only the head start.
static EQUATION_BUDGET: LazyLock<AllocationBudget> =
    LazyLock::new(|| AllocationBudget::new(16 * 1024 * 1024));

/// The terms of one covered input's signature equation.
pub(crate) struct EquationInput {
    /// Position among the block's external entrypoints.
    index: usize,
    key: [u8; 32],
    message: [u8; 32],
    signature: [u8; 64],
}

impl EquationInput {
    /// Copy the equation of `tx`, whose payload hash is `message`. `None` unless its bound
    /// witness holds a single Ed25519 key, the only kind that ordered groups verify.
    pub(crate) fn of(
        tx: &SignedTransaction,
        index: usize,
        message: &HashOf<TransactionPayload>,
    ) -> Option<Self> {
        let AuthorizingKeys::Single {
            algorithm: Algorithm::Ed25519,
            key,
        } = tx
            .bound_authority_witness()
            .and_then(|bound| bound.authorizing_keys())
            .ok()?
        else {
            return None;
        };
        Some(Self {
            index,
            key: key.try_into().ok()?,
            message: *message.as_ref(),
            signature: tx.signature().payload().payload().try_into().ok()?,
        })
    }
}

/// One slot for the equation terms of each input, admitted before any worker fills them.
pub(crate) struct EquationInputs {
    slots: ChargedBuffer<Option<EquationInput>>,
    /// Pays for the batches and the proofs that the workers allocate later.
    results: AllocationReservation,
}

impl EquationInputs {
    /// Empty slots for `count` inputs, or `None` if their equations do not fit in memory.
    pub(crate) fn new(count: usize) -> Option<Self> {
        Self::within(count, &EQUATION_BUDGET)
    }

    fn within(count: usize, budget: &AllocationBudget) -> Option<Self> {
        let proofs = count.checked_mul(size_of::<Option<Ed25519EquationEvidence>>())?;
        let batches = count
            .div_ceil(EQUATIONS)
            .checked_mul(size_of::<EquationBatch>())?;
        let results = budget
            .try_reserve_bytes(proofs.checked_add(batches)?)
            .ok()?;
        let mut slots = ChargedBuffer::new(count, budget).ok()?;
        for _ in 0..count {
            slots.push_reserved(None);
        }
        Some(Self { slots, results })
    }

    /// The slots in input order. One left empty has no equation to verify early.
    pub(crate) fn slots_mut(&mut self) -> &mut [Option<EquationInput>] {
        self.slots.as_mut_slice()
    }
}

/// Consecutive equations, and one slot for each after they ran.
struct EquationBatch {
    range: Range<usize>,
    /// A failed equation leaves `None`, exactly as if it had never run.
    proofs: OnceLock<Vec<Option<Ed25519EquationEvidence>>>,
}

/// Every equation of one proposal, grouped by key so that repeated payers share a table.
pub(crate) struct Equations {
    /// Every slot that a batch covers holds the terms of an input.
    inputs: ChargedBuffer<Option<EquationInput>>,
    batches: Vec<EquationBatch>,
    /// Test-only fault or delay, taken from the State thread that starts the work.
    #[cfg(test)]
    hook: Option<super::valid::payment_overlap_probe::EquationHook>,
    /// Returned only after the batches and their proofs are freed.
    _results: AllocationReservation,
}

/// The key of one slot. Empty slots sort before every key.
fn slot_key(slot: &Option<EquationInput>) -> Option<&[u8; 32]> {
    slot.as_ref().map(|input| &input.key)
}

impl Batches for Equations {
    fn count(&self) -> usize {
        self.batches.len()
    }

    fn run(&self, batch: usize) {
        #[cfg(test)]
        if let Some(hook) = &self.hook {
            hook(batch);
        }
        let batch = &self.batches[batch];
        let inputs = &self.inputs.as_slice()[batch.range.clone()];
        let mut proofs = Vec::new();
        // Without memory for its proofs this batch answers nothing, as if it had never run.
        if proofs.try_reserve_exact(inputs.len()).is_err() {
            return;
        }
        proofs.resize(inputs.len(), None);
        let mut rest = proofs.as_mut_slice();
        for run in inputs.chunk_by(|a, b| slot_key(a) == slot_key(b)) {
            let (slots, later) = std::mem::take(&mut rest).split_at_mut(run.len());
            rest = later;
            let Some(Ok(key)) =
                slot_key(&run[0]).map(|key| iroha_crypto::ed25519_parse_public_key(key))
            else {
                continue;
            };
            key.verify_equations_for_evidence(run.iter().zip(slots).map(|(input, slot)| {
                let input = input.as_ref().expect("batches cover only filled slots");
                (input.message.as_slice(), input.signature.as_slice(), slot)
            }));
        }
        let _ = batch.proofs.set(proofs);
    }
}

/// Signature equations of a gated proposal, started before its second wire comparison.
pub(crate) type EarlyEquations = Ahead<Equations>;

impl Ahead<Equations> {
    /// Group the equations by key and start them. `None` if there is nothing to verify.
    pub(crate) fn equations(pool: &rayon::ThreadPool, inputs: EquationInputs) -> Option<Self> {
        let EquationInputs {
            slots: mut inputs,
            results,
        } = inputs;
        let slots = inputs.as_mut_slice();
        pool.install(|| slots.par_sort_unstable_by(|a, b| slot_key(a).cmp(&slot_key(b))));
        let empty = slots.partition_point(Option::is_none);
        let filled = &slots[empty..];
        if filled.is_empty() {
            return None;
        }
        let batch = |range| EquationBatch {
            range,
            proofs: OnceLock::new(),
        };
        let mut batches = Vec::new();
        batches
            .try_reserve_exact(filled.len().div_ceil(EQUATIONS))
            .ok()?;
        let (mut start, mut end) = (empty, empty);
        for run in filled.chunk_by(|a, b| slot_key(a) == slot_key(b)) {
            // Equal parts, none below the minimum unless the whole run is. A shorter part would
            // pay for a table of its own and still get the narrow one.
            let (first, parts) = (end, (run.len() / EQUATIONS).max(1));
            for part in 1..=parts {
                end = first + run.len() * part / parts;
                if end - start >= EQUATIONS {
                    batches.push(batch(start..end));
                    start = end;
                }
            }
        }
        if start < end {
            batches.push(batch(start..end));
        }
        #[cfg(test)]
        let hook = super::valid::payment_overlap_probe::start_equations(filled.len());
        let work = Equations {
            inputs,
            batches,
            #[cfg(test)]
            hook,
            _results: results,
        };
        Some(Self::start(pool, Arc::new(work)))
    }

    /// Finish the equations and hand each proof over with its input's position. The proofs are
    /// evidence only: they name their own key, message and signature, and the ordered groups
    /// match those again and verify whatever is missing.
    pub(crate) fn into_proofs(self, mut visit: impl FnMut(usize, Ed25519EquationEvidence)) {
        let work = self.into_finished();
        for batch in &work.batches {
            let proofs = batch.proofs.get().into_iter().flatten();
            let inputs = &work.inputs.as_slice()[batch.range.clone()];
            for (input, proof) in inputs.iter().flatten().zip(proofs) {
                if let Some(proof) = proof {
                    visit(input.index, *proof);
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
