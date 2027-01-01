//! Schedules, cancellation and evidence of work started ahead of State.

use std::sync::{
    Weak,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc::{Receiver, Sender, channel},
};

use iroha_crypto::{Hash, KeyPair};

use super::*;

/// Every worker of a pool held inside a job until this guard is dropped.
pub(crate) struct BlockedPool(Vec<Sender<()>>);

impl BlockedPool {
    /// Return once no worker can start another job, or at once without `blocked`.
    pub(crate) fn new(pool: &rayon::ThreadPool, blocked: bool) -> Self {
        let workers = if blocked {
            pool.current_num_threads()
        } else {
            0
        };
        let (started, all) = channel();
        let releases = (0..workers)
            .map(|_| {
                let (release, held) = channel::<()>();
                let started = started.clone();
                pool.spawn(move || {
                    started.send(()).expect("the test is still waiting");
                    let _ = held.recv();
                });
                release
            })
            .collect();
        for _ in 0..workers {
            all.recv().expect("every worker starts one job");
        }
        Self(releases)
    }

    /// Let every worker continue.
    fn release(&mut self) {
        self.0.clear();
    }
}

fn pool(workers: usize) -> rayon::ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()
        .unwrap()
}

/// Count the runs of every batch. The first may wait for a signal, and one may unwind.
#[derive(Default)]
struct Trace {
    runs: Vec<AtomicUsize>,
    /// Batch 0 reports that it runs and then waits.
    hold: Option<Mutex<(Sender<()>, Receiver<()>)>>,
    fault: Option<usize>,
}

impl Trace {
    fn new(count: usize) -> Self {
        Self {
            runs: (0..count).map(|_| AtomicUsize::new(0)).collect(),
            ..Self::default()
        }
    }

    fn counts(&self) -> Vec<usize> {
        self.runs
            .iter()
            .map(|count| count.load(Ordering::Relaxed))
            .collect()
    }
}

impl Batches for Trace {
    fn count(&self) -> usize {
        self.runs.len()
    }

    fn run(&self, batch: usize) {
        self.runs[batch].fetch_add(1, Ordering::Relaxed);
        if batch == 0
            && let Some(hold) = &self.hold
        {
            let hold = hold.lock().unwrap();
            hold.0.send(()).unwrap();
            let _ = hold.1.recv();
        }
        if self.fault == Some(batch) {
            std::panic::panic_any("injected batch unwind");
        }
    }
}

#[test]
fn every_batch_runs_once_with_and_without_workers() {
    for workers in [1, 3] {
        for count in [0, 1, 2, 50] {
            let pool = pool(workers);
            let ahead = Ahead::start(&pool, Arc::new(Trace::new(count)));
            assert_eq!(ahead.into_finished().counts(), vec![1; count]);
        }
    }
}

/// State neither waits for a busy pool to start its work nor for one to finish it.
#[test]
fn state_goes_on_and_finishes_alone_while_every_worker_is_blocked() {
    let pool = pool(2);
    let mut blocked = BlockedPool::new(&pool, true);
    let ahead = Ahead::start(&pool, Arc::new(Trace::new(9)));
    ahead.finish(4);
    let counts = |ahead: &Ahead<Trace>| ahead.0.lock().work.as_ref().unwrap().counts();
    assert_eq!(counts(&ahead), [1, 1, 1, 1, 0, 0, 0, 0, 0]);
    ahead.finish(usize::MAX);
    assert_eq!(counts(&ahead), [1; 9]);
    blocked.release();
    assert_eq!(ahead.into_finished().counts(), [1; 9]);
}

/// Dropping the owner waits only for the batch that runs. It retires every input before it
/// returns, although the jobs still sit in the queue of a blocked pool.
#[test]
fn an_early_return_cancels_the_remaining_batches_and_releases_their_inputs() {
    let pool = pool(2);
    let _blocked = BlockedPool::new(&pool, true);
    let work = Arc::new(Trace::new(1_000));
    let inputs: Weak<Trace> = Arc::downgrade(&work);
    drop(Ahead::start(&pool, work));
    assert!(inputs.upgrade().is_none());

    let pool = self::pool(1);
    let (running, started) = channel();
    let (release, held) = channel();
    let mut work = Trace::new(1_000);
    work.hold = Some(Mutex::new((running, held)));
    let work = Arc::new(work);
    let observer = Arc::clone(&work);
    let ahead = Ahead::start(&pool, work);
    let shared = Arc::clone(&ahead.0);
    started.recv().unwrap();
    let dropped = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            drop(ahead);
            dropped.store(true, Ordering::SeqCst);
        });
        // The owner first cancels, and only then waits for the batch held here.
        while shared.lock().work.is_some() {
            std::thread::yield_now();
        }
        assert!(!dropped.load(Ordering::SeqCst));
        drop(release);
    });
    assert_eq!(observer.counts().iter().sum::<usize>(), 1);
    assert_eq!(Arc::strong_count(&observer), 1);
}

/// The original panic reaches the thread that asks for the results. A caller that already has
/// an earlier outcome never sees it.
#[test]
fn a_panic_reaches_only_the_caller_that_needs_the_results() {
    for workers in [1, 3] {
        let pool = pool(workers);
        let start = || {
            let mut work = Trace::new(20);
            work.fault = Some(5);
            Ahead::start(&pool, Arc::new(work))
        };
        drop(start());
        for blocked in [false, true] {
            let _blocked = BlockedPool::new(&pool, blocked);
            let ahead = start();
            let panic = catch_unwind(AssertUnwindSafe(|| ahead.finish(usize::MAX))).unwrap_err();
            assert_eq!(panic.downcast_ref::<&str>(), Some(&"injected batch unwind"));
        }
        // The worker survives and keeps serving the pool.
        assert_eq!(pool.install(|| 7), 7);
    }
}

/// A request that State submits later runs after at most one batch, not after the suffix.
#[test]
fn the_pool_serves_state_between_two_batches() {
    let pool = pool(1);
    let (running, started) = channel();
    let (release, held) = channel::<()>();
    let mut work = Trace::new(1_000);
    work.hold = Some(Mutex::new((running, held)));
    let work = Arc::new(work);
    let ahead = Ahead::start(&pool, Arc::clone(&work));
    started.recv().unwrap();
    let (answer, answered) = channel();
    let observer = Arc::clone(&work);
    pool.spawn(move || {
        let before = observer.counts().iter().sum::<usize>();
        answer.send(before).unwrap();
    });
    drop(release);
    assert_eq!(answered.recv().unwrap(), 1);
    assert_eq!(ahead.into_finished().counts(), vec![1; 1_000]);
}

/// One worker and two owners: a request still waits for at most one batch of each, whatever
/// is left of either.
#[test]
fn a_request_waits_for_at_most_one_batch_of_each_owner() {
    let pool = pool(1);
    let (running, started) = channel();
    let (release, held) = channel::<()>();
    let mut work = Trace::new(1_000);
    work.hold = Some(Mutex::new((running, held)));
    let works = [Arc::new(work), Arc::new(Trace::new(1_000))];
    let [first, second] = works
        .each_ref()
        .map(|work| Ahead::start(&pool, Arc::clone(work)));
    started.recv().unwrap();
    let (answer, answered) = channel();
    let observers = works.clone();
    pool.spawn(move || {
        let before = observers.map(|work| work.counts().iter().sum::<usize>());
        answer.send(before).unwrap();
    });
    drop(release);
    let before = answered.recv().unwrap();
    assert_eq!(before[0], 1);
    assert!(before[1] <= 1, "{before:?}");
    for ahead in [first, second] {
        assert_eq!(ahead.into_finished().counts(), vec![1; 1_000]);
    }
}

/// Move `inputs` into the slots that a worker would have filled.
fn slots(inputs: Vec<EquationInput>, budget: &AllocationBudget) -> Option<EquationInputs> {
    let mut slots = EquationInputs::within(inputs.len(), budget)?;
    for (slot, input) in slots.slots_mut().iter_mut().zip(inputs) {
        *slot = Some(input);
    }
    Some(slots)
}

/// Three interleaved payers over several batches, one short, with bad signatures among them.
fn equations(count: usize) -> (Vec<EquationInput>, Vec<Option<Ed25519EquationEvidence>>) {
    let signers = [1_u8, 2, 3]
        .map(|seed| KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::Ed25519));
    (0..count)
        .map(|index| {
            let signer = &signers[if index % 7 == 0 { 2 } else { index % 2 }];
            let message: [u8; 32] = Hash::new(index.to_le_bytes()).into();
            let mut signature: [u8; 64] =
                iroha_crypto::Signature::try_new(signer.private_key(), &message)
                    .unwrap()
                    .payload()
                    .try_into()
                    .unwrap();
            if matches!(index, 5 | 73 | 219) {
                signature[3] ^= 1;
            }
            let key: [u8; 32] = signer.public_key().to_bytes().1.try_into().unwrap();
            let proof = iroha_crypto::ed25519_parse_public_key(&key)
                .unwrap()
                .verify_equation_for_evidence(&message, &signature);
            let input = EquationInput {
                index,
                key,
                message,
                signature,
            };
            (input, proof)
        })
        .unzip()
}

#[test]
fn equations_give_exactly_the_serial_evidence_at_the_original_positions() {
    let pool = pool(3);
    let budget = AllocationBudget::new(1 << 20);
    for empty in [0, 5] {
        let nothing = EquationInputs::within(empty, &budget).unwrap();
        assert!(Ahead::equations(&pool, nothing).is_none());
    }
    for count in [1, 63, 64, 65, 300] {
        let (inputs, expected) = equations(count);
        assert_eq!(
            expected.iter().filter(|proof| proof.is_none()).count(),
            [5, 73, 219].iter().filter(|&&bad| bad < count).count()
        );
        let mut found = vec![None; count];
        Ahead::equations(&pool, slots(inputs, &budget).unwrap())
            .unwrap()
            .into_proofs(|index, proof| {
                assert!(found[index].replace(proof).is_none(), "one proof per input");
            });
        assert_eq!(found, expected);
        assert_eq!(budget.reserved_bytes(), 0);
    }
}

/// Inputs with no equation of their own leave gaps that move no other proof.
#[test]
fn empty_slots_are_skipped_and_keep_every_other_position() {
    let pool = pool(3);
    let budget = AllocationBudget::new(1 << 20);
    let (inputs, mut expected) = equations(300);
    let mut inputs = slots(inputs, &budget).unwrap();
    for index in (0..300).filter(|index| index % 3 == 0) {
        inputs.slots_mut()[index] = None;
        expected[index] = None;
    }
    let mut found = vec![None; 300];
    Ahead::equations(&pool, inputs)
        .unwrap()
        .into_proofs(|index, proof| found[index] = Some(proof));
    assert_eq!(found, expected);
}

/// The budget admits terms, batches and proofs together before any of them exists, and gets
/// everything back as soon as the owner has finished or abandoned the work.
#[test]
fn equations_that_do_not_fit_are_refused_whole() {
    let budget = AllocationBudget::new(1 << 20);
    let (inputs, expected) = equations(300);
    drop(slots(inputs, &budget).unwrap());
    let needed = budget.peak_reserved_bytes();
    assert!(needed >= 300 * size_of::<Option<Ed25519EquationEvidence>>());
    assert_eq!(budget.reserved_bytes(), 0);

    let short = AllocationBudget::new(needed - 1);
    assert!(EquationInputs::within(300, &short).is_none());
    assert_eq!(short.reserved_bytes(), 0);
    assert!(EquationInputs::within(usize::MAX, &short).is_none());

    let exact = AllocationBudget::new(needed);
    let pool = pool(2);
    let start = || slots(equations(300).0, &exact).unwrap();
    let ahead = Ahead::equations(&pool, start()).unwrap();
    assert_eq!(exact.reserved_bytes(), needed);
    drop(ahead);
    assert_eq!(exact.reserved_bytes(), 0);
    let mut proofs = 0;
    Ahead::equations(&pool, start())
        .unwrap()
        .into_proofs(|_, _| proofs += 1);
    assert_eq!(proofs, expected.iter().flatten().count());
    assert_eq!(exact.reserved_bytes(), 0);
}

/// Every payer's run is cut into parts that can repay the widest table, and nothing is left
/// out. The payers of 450 inputs sign 193, 192 and 65 of them, so equal parts matter.
#[test]
fn equation_batches_cover_every_input_once_in_bounded_steps() {
    let pool = pool(2);
    let budget = AllocationBudget::new(1 << 20);
    for count in [65, 200, 450, 1_000] {
        let (inputs, _) = equations(count);
        let ahead = Ahead::equations(&pool, slots(inputs, &budget).unwrap()).unwrap();
        let work = Arc::clone(ahead.0.lock().work.as_ref().unwrap());
        let sorted = work.inputs.as_slice();
        assert!(sorted.iter().all(Option::is_some));
        assert!(sorted.is_sorted_by(|a, b| slot_key(a) <= slot_key(b)));
        let signed_by = |key| sorted.iter().filter(|slot| slot_key(slot) == key).count();
        let mut next = 0;
        for (number, batch) in work.batches.iter().enumerate() {
            assert_eq!(batch.range.start, next);
            next = batch.range.end;
            let len = batch.range.len();
            assert!(len < 3 * EQUATIONS);
            assert!(len >= EQUATIONS || number + 1 == work.batches.len());
            for part in sorted[batch.range.clone()].chunk_by(|a, b| slot_key(a) == slot_key(b)) {
                assert!(part.len() >= EQUATIONS.min(signed_by(slot_key(&part[0]))));
            }
        }
        assert_eq!(next, count);
    }
}
