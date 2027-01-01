//! Exercise row scheduling independently of the host pool's work-stealing order.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

use super::{AvailabilityError, Crypto, Hash32, Signature, ordered_rows, row_digest};
use crate::{
    crypto::{AggregationError, AvailabilityWorkers},
    testing::FakeCrypto,
    types::{AggregateSignature, PublicKey},
};

/// A synchronous visitor with a recorded dispatch width and controlled callback order.
struct Schedule {
    /// Number of visitor callbacks requested at each join.
    widths: Mutex<Vec<usize>>,
    /// Actual visits, including skipped or duplicated callbacks.
    run: fn(usize, &(dyn Fn(usize) + Sync)),
}

impl AvailabilityWorkers for Schedule {
    fn for_each_row(&self, count: usize, visit: &(dyn Fn(usize) + Sync)) {
        self.widths.lock().unwrap().push(count);
        (self.run)(count, visit);
    }
}

impl Crypto for Schedule {
    fn availability_workers(&self) -> Option<&dyn AvailabilityWorkers> {
        Some(self)
    }

    fn hash_chunks(&self, chunks: &[&[u8]]) -> Hash32 {
        FakeCrypto::new().hash_chunks(chunks)
    }

    fn verify(&self, key: &PublicKey, msg: &[u8], sig: &Signature) -> bool {
        FakeCrypto::new().verify(key, msg, sig)
    }

    fn aggregate(&self, sigs: &[Signature]) -> Result<AggregateSignature, AggregationError> {
        FakeCrypto::new().aggregate(sigs)
    }

    fn verify_aggregate(&self, keys: &[&PublicKey], msg: &[u8], sig: &AggregateSignature) -> bool {
        FakeCrypto::new().verify_aggregate(keys, msg, sig)
    }

    fn verify_aggregate_multi(
        &self,
        groups: &[(Vec<&PublicKey>, Vec<u8>)],
        sig: &AggregateSignature,
    ) -> bool {
        FakeCrypto::new().verify_aggregate_multi(groups, sig)
    }
}

/// Count real digest evaluations as well as joins, including a partially filled final window.
#[test]
fn pooled_digests_match_serial_once_per_row_across_windows() {
    let mut schedule = Schedule {
        widths: Mutex::default(),
        run: |count, visit| {
            for index in (0..count).rev() {
                visit(index);
                visit(index);
            }
        },
    };
    let collect = |crypto: &dyn Crypto, count, parallel| {
        let calls = AtomicUsize::new(0);
        let mut hashes = Vec::new();
        ordered_rows(
            crypto,
            count,
            parallel,
            |index, verifier| {
                calls.fetch_add(1, Ordering::Relaxed);
                row_digest(verifier, &index.to_be_bytes())
            },
            |hash| {
                hashes.push(hash);
                Ok::<_, AvailabilityError>(())
            },
            None,
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), count);
        hashes
    };
    for count in [0, 5, 6, 32, 33, 90, 96, 97, 102, 1024] {
        let serial = collect(&FakeCrypto::new(), count, true);
        assert_eq!(collect(&schedule, count, false), serial);
        assert!(schedule.widths.get_mut().unwrap().is_empty());
        assert_eq!(collect(&schedule, count, true), serial);
        let widths = schedule.widths.get_mut().unwrap();
        assert_eq!(widths.len(), if count < 6 { 0 } else { count.div_ceil(96) });
        assert!(widths.iter().all(|width| (1..=32).contains(width)));
        widths.clear();
    }
    schedule.run = |_, _| {};
    assert_eq!(
        collect(&schedule, 102, true),
        collect(&FakeCrypto::new(), 102, true)
    );
}

/// The work of the calling thread runs once, beside the first window only. Rows that stay
/// on the calling thread never start it, and a failing row neither skips nor repeats it.
#[test]
fn calling_thread_work_runs_once_and_only_beside_shared_rows() {
    let schedule = Schedule {
        widths: Mutex::default(),
        run: |count, visit| (0..count).for_each(visit),
    };
    let run = |crypto: &dyn Crypto, count: usize, parallel, refused: usize| {
        let mut calls = 0;
        let mut consumed = 0;
        let mut beside = || calls += 1;
        let result = ordered_rows(
            crypto,
            count,
            parallel,
            |index, _| {
                if index == refused {
                    Err(AvailabilityError::Signature)
                } else {
                    Ok(())
                }
            },
            |result| {
                result?;
                consumed += 1;
                Ok::<_, AvailabilityError>(())
            },
            Some(&mut beside),
        );
        assert_eq!(result.is_err(), refused < count);
        assert_eq!(consumed, refused.min(count));
        calls
    };
    for count in [6, 96, 97, 300] {
        for refused in [0, 5, count] {
            assert_eq!(run(&schedule, count, true, refused), 1);
            assert_eq!(run(&schedule, count, false, refused), 0);
            assert_eq!(run(&FakeCrypto::new(), count, true, refused), 0);
        }
    }
    assert_eq!(run(&schedule, 5, true, 5), 0);
}

/// A later rejection can stop dispatch while an earlier check is still in flight.
/// Only results preceding the first signed error can be consumed.
#[test]
fn pooled_row_failure_waits_for_the_earlier_index() {
    let schedule = Schedule {
        widths: Mutex::default(),
        run: |count, visit| {
            std::thread::scope(|scope| {
                scope.spawn(|| visit(0));
                visit(1);
            });
            // A visitor that starts after either failure must do no further work.
            for index in 2..count {
                visit(index);
            }
        },
    };
    let (release, wait) = mpsc::channel();
    let wait = Mutex::new(wait);
    let calls = AtomicUsize::new(0);
    let mut consumed = 0;
    let result = ordered_rows(
        &schedule,
        102,
        true,
        |index, _| {
            calls.fetch_add(1, Ordering::Relaxed);
            match index {
                2 => {
                    wait.lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap();
                    Err(AvailabilityError::Frame)
                }
                34 => {
                    release.send(()).unwrap();
                    Err(AvailabilityError::Signature)
                }
                _ => Ok(()),
            }
        },
        |result| {
            result?;
            consumed += 1;
            Ok::<_, AvailabilityError>(())
        },
        None,
    );
    assert_eq!(result, Err(AvailabilityError::Frame));
    assert_eq!(consumed, 2);
    assert_eq!(calls.load(Ordering::Relaxed), 35);
    assert_eq!(*schedule.widths.lock().unwrap(), [32]);
}
