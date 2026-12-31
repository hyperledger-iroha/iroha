//! Thread-local controls for exercising the real signature and digest schedules.

use iroha_allocation::AllocationBudget;
use std::{
    cell::RefCell,
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// The work ahead of State to force on the validating thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// The ordinary schedule. No equation starts ahead, and the private scratch pool admits
    /// no staged digest.
    Original,
    /// Start both and let State use them.
    Complete,
    /// Keep the first early equation batch running until State has staged the digests, which
    /// comes after every check between the block's gate and the input verdicts.
    Held,
    /// Unwind every staged digest batch.
    DigestPanic,
    /// Unwind every equation job, whether started ahead or at the verdicts.
    WorkerPanic,
}

/// What one validation actually did.
#[derive(Debug, Default)]
struct Seen {
    executions: AtomicUsize,
    ahead: AtomicUsize,
    grouped: AtomicUsize,
    staged: AtomicUsize,
    resumed: AtomicUsize,
}

/// [`Seen`] after the validation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    /// Equations started by the driver before the second wire comparison.
    pub(super) ahead: usize,
    /// Missing equations divided among the workers at the verdicts.
    pub(super) grouped: usize,
    /// Payment blocks offered for staging.
    pub(super) staged: usize,
    /// Staged plans accepted after Network admission.
    pub(super) resumed: usize,
}

/// Whether State has staged the digests.
#[derive(Default)]
struct Passed(Mutex<bool>, Condvar);

impl Passed {
    fn set(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.1.notify_all();
    }

    /// The limit only turns a deadlock into a failure.
    fn wait(&self) {
        let passed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (passed, _) = self
            .1
            .wait_timeout_while(passed, Duration::from_mins(5), |passed| !*passed)
            .unwrap_or_else(PoisonError::into_inner);
        assert!(
            *passed,
            "State waited for an equation ahead of its verdicts"
        );
    }
}

/// Runs on a worker before each early equation batch.
pub(crate) type EquationHook = Arc<dyn Fn(usize) + Send + Sync>;

#[derive(Clone)]
struct Control {
    mode: Mode,
    budget: AllocationBudget,
    seen: Arc<Seen>,
    passed: Arc<Passed>,
}

impl Control {
    fn new(mode: Mode) -> Self {
        let limit = if mode == Mode::Original { 0 } else { 16 << 20 };
        Self {
            mode,
            budget: AllocationBudget::new(limit),
            seen: Arc::default(),
            passed: Arc::default(),
        }
    }

    fn counts(&self) -> Counts {
        let read = |count: &AtomicUsize| count.load(Ordering::Relaxed);
        Counts {
            ahead: read(&self.seen.ahead),
            grouped: read(&self.seen.grouped),
            staged: read(&self.seen.staged),
            resumed: read(&self.seen.resumed),
        }
    }

    /// Whatever the outcome was, it must have returned every scratch charge.
    fn check(&self) -> Counts {
        let counts = self.counts();
        assert_eq!(self.budget.reserved_bytes(), 0, "{:?}", self.mode);
        assert_eq!(
            self.budget.peak_reserved_bytes() > 0,
            counts.staged > 0 && self.mode != Mode::Original,
            "{:?}",
            self.mode
        );
        counts
    }
}

thread_local! {
    /// One validation at a time on the validating thread. No global scratch pressure.
    static CONTROL: RefCell<Option<Control>> = const { RefCell::new(None) };
}

/// Hand an injection to the executor that owns this exact test pool, for every attempt it
/// makes. Other chains and concurrent validations never inherit the injection.
static WORKERS: Mutex<Vec<(Arc<rayon::ThreadPool>, Control)>> = Mutex::new(Vec::new());

/// Retire caller controls on both normal completion and unwind.
pub(crate) struct Reset;

impl Drop for Reset {
    fn drop(&mut self) {
        let _ = CONTROL.take();
    }
}

fn control<T>(read: impl FnOnce(&Control) -> T) -> Option<T> {
    CONTROL.with_borrow(|control| control.as_ref().map(read))
}

/// Bind the injection, if any, on the real State thread for one execution.
pub(crate) fn bind_worker(state: &crate::state::State) -> Option<Reset> {
    let pool = state.pipeline_parallelism().pool()?;
    let injected = WORKERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(target, _)| Arc::ptr_eq(target, &pool))?
        .1
        .clone();
    injected.seen.executions.fetch_add(1, Ordering::Relaxed);
    assert!(CONTROL.replace(Some(injected)).is_none());
    Some(Reset)
}

/// Run through the executor's actual panic boundary and check its refunds.
pub(super) fn on_worker<T>(
    pool: &Arc<rayon::ThreadPool>,
    selected: Mode,
    execute: impl FnOnce() -> T,
) -> (T, Counts) {
    let control = Control::new(selected);
    WORKERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((Arc::clone(pool), control.clone()));
    let result = execute();
    WORKERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|(target, _)| !Arc::ptr_eq(target, pool));
    assert_ne!(control.seen.executions.load(Ordering::Relaxed), 0);
    (result, control.check())
}

/// Compare the observed digest schedule and the lifetime of every scratch charge.
pub(super) fn run<T>(selected: Mode, expected: (usize, usize), validate: impl FnOnce() -> T) -> T {
    let control = Control::new(selected);
    let _reset = Reset;
    assert!(CONTROL.replace(Some(control.clone())).is_none());
    let result = validate();
    let counts = control.check();
    assert_eq!((counts.staged, counts.resumed), expected, "{selected:?}");
    result
}

/// The counts so far of the validation under control on this thread.
pub(super) fn counts() -> Counts {
    control(Control::counts).unwrap_or_default()
}

/// Whether the driver must leave every equation to the verdicts.
pub(crate) fn ordinary() -> bool {
    control(|control| control.mode == Mode::Original).unwrap_or(false)
}

/// Note equations started ahead. The workers take only the returned hook from their caller.
pub(crate) fn start_equations(count: usize) -> Option<EquationHook> {
    let (mode, passed) = control(|control| {
        control.seen.ahead.fetch_add(count, Ordering::Relaxed);
        (control.mode, Arc::clone(&control.passed))
    })?;
    match mode {
        Mode::WorkerPanic => Some(Arc::new(|_| {
            std::panic::panic_any("injected equation worker unwind")
        })),
        Mode::Held => Some(Arc::new(move |batch| {
            if batch == 0 {
                passed.wait();
            }
        })),
        Mode::Original | Mode::Complete | Mode::DigestPanic => None,
    }
}

/// Note equations left to the grouped walk, and return the fault for its workers.
pub(super) fn group_equations(missing: usize) -> bool {
    control(|control| {
        control.seen.grouped.store(missing, Ordering::Relaxed);
        control.mode == Mode::WorkerPanic
    })
    .unwrap_or(false)
}

/// Note a payment block offered for staging. Its private budget gives exact refund counts
/// even during concurrent tests.
pub(crate) fn stage() -> Option<AllocationBudget> {
    control(|control| {
        control.seen.staged.fetch_add(1, Ordering::Relaxed);
        control.passed.set();
        control.budget.clone()
    })
}

/// The fault for the workers that hash a staged plan.
pub(crate) fn panic_digests() -> bool {
    control(|control| control.mode == Mode::DigestPanic).unwrap_or(false)
}

/// Count only plans that actually passed the frozen call checks.
pub(crate) fn resumed() {
    control(|control| control.seen.resumed.fetch_add(1, Ordering::Relaxed));
}
