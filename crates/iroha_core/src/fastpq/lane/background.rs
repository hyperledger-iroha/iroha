//! Processor time for proofs that no block, vote or settlement waits for.
//!
//! The producer proves committed sources for this node's own durable store. The process-wide
//! Rayon pool also runs block execution and settlement-proof verification, which the network
//! does wait for, and Rayon has no priorities: a proof that takes minutes holds its workers
//! for minutes. These workers are separate, and they ask the operating system to run them
//! behind every ordinary thread of the node. Scheduling never changes proof bytes or results.
use iroha_config::parameters::defaults::concurrency::TOKIO_STACK_BYTES;
use iroha_logger::warn;
use rayon::{ThreadPool, ThreadPoolBuildError, ThreadPoolBuilder};
use std::num::NonZeroUsize;

/// Dedicated low-priority workers owned by one producer generation.
pub(super) struct BackgroundWorkers {
    pool: ThreadPool,
}

impl BackgroundWorkers {
    /// Start `workers` threads, or as many as the process-wide Rayon pool has.
    pub(super) fn new(workers: Option<NonZeroUsize>) -> Result<Self, ThreadPoolBuildError> {
        let workers = workers.map_or_else(rayon::current_num_threads, NonZeroUsize::get);
        let pool = ThreadPoolBuilder::new()
            .num_threads(workers)
            .thread_name(|index| format!("fastpq-proof-{index}"))
            // The outermost proof frames move here from the blocking worker that calls `run`.
            .stack_size(TOKIO_STACK_BYTES)
            .start_handler(|index| {
                if let Err(error) = yield_to_ordinary_threads() {
                    warn!(index, %error, "FASTPQ proof worker keeps ordinary scheduling priority");
                }
            })
            .build()?;
        Ok(Self { pool })
    }

    /// Run `compute` and everything it parallelizes on these workers, and wait for it.
    ///
    /// Only arithmetic over owned inputs belongs here. A State view, a Kura lock or any other
    /// shared guard held by a worker would make ordinary threads wait for a low-priority one.
    pub(super) fn run<T: Send>(&self, compute: impl FnOnce() -> T + Send) -> T {
        self.pool.install(compute)
    }
}

/// Put the calling thread behind every thread of ordinary priority.
#[cfg(target_os = "linux")]
fn yield_to_ordinary_threads() -> std::io::Result<()> {
    // Linux keeps the nice value per thread, and zero names the calling one.
    Ok(rustix::process::setpriority_process(None, 19)?)
}

/// Put the calling thread behind every thread of ordinary priority.
#[cfg(target_vendor = "apple")]
#[allow(
    unsafe_code,
    reason = "the C library offers the only per-thread scheduling class on this system"
)]
fn yield_to_ordinary_threads() -> std::io::Result<()> {
    let class = libc::qos_class_t::QOS_CLASS_UTILITY;
    // SAFETY: the call changes only the calling thread's scheduling class and borrows nothing.
    match unsafe { libc::pthread_set_qos_class_self_np(class, 0) } {
        0 => Ok(()),
        code => Err(std::io::Error::from_raw_os_error(code)),
    }
}

/// Other systems run these workers at ordinary priority on their separate pool.
#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
fn yield_to_ordinary_threads() -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::prelude::*;

    #[test]
    fn workers_default_to_the_process_wide_width() {
        let workers = BackgroundWorkers::new(None).unwrap();
        assert_eq!(
            workers.run(rayon::current_num_threads),
            rayon::current_num_threads()
        );
    }

    #[test]
    fn parallel_work_stays_on_the_configured_background_workers() {
        let workers = BackgroundWorkers::new(NonZeroUsize::new(2)).unwrap();
        let names = workers.run(|| {
            (0..64)
                .into_par_iter()
                .map(|_| std::thread::current().name().map(ToOwned::to_owned))
                .collect::<Vec<_>>()
        });
        assert_eq!(names.len(), 64);
        for name in names {
            let name = name.expect("background workers are named");
            assert!(name.starts_with("fastpq-proof-"), "{name}");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn workers_run_behind_ordinary_threads_and_leave_the_caller_alone() {
        let before = rustix::process::getpriority_process(None).unwrap();
        let workers = BackgroundWorkers::new(NonZeroUsize::new(1)).unwrap();
        assert_eq!(
            workers.run(|| rustix::process::getpriority_process(None).unwrap()),
            19
        );
        assert_eq!(rustix::process::getpriority_process(None).unwrap(), before);
    }

    #[test]
    #[cfg(target_vendor = "apple")]
    #[allow(unsafe_code, reason = "reading a thread's class needs the C library")]
    fn workers_run_behind_ordinary_threads_and_leave_the_caller_alone() {
        fn class() -> u32 {
            let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
            let mut relative = 0;
            // SAFETY: both out-pointers refer to live locals of the calling thread.
            let code = unsafe {
                libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative)
            };
            assert_eq!(code, 0);
            class as u32
        }
        let before = class();
        let workers = BackgroundWorkers::new(NonZeroUsize::new(1)).unwrap();
        assert_eq!(
            workers.run(class),
            libc::qos_class_t::QOS_CLASS_UTILITY as u32
        );
        assert_eq!(class(), before);
    }
}
