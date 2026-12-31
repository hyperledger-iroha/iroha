//! Scheduler-only lifetime, ordering and codec controls; these grant no protocol authority.

use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::Duration;

#[test]
fn independent_workers_join_before_ordered_results_and_partial_failure() {
    for fail in [false, true] {
        let (entered, starts) = mpsc::channel();
        let gates: [_; 3] = std::array::from_fn(|_| mpsc::channel());
        let [a, b, c] = gates;
        let receivers = [Mutex::new(a.1), Mutex::new(b.1), Mutex::new(c.1)];
        let exited = AtomicUsize::new(0);
        thread::scope(|scope| {
            let controller = scope.spawn(move || {
                for _ in 0..3 {
                    starts.recv_timeout(Duration::from_secs(10)).unwrap();
                }
                // A serial implementation cannot reach these releases. Out-of-order worker
                // completion must still produce provider order, including an earlier error.
                c.0.send(()).unwrap();
                b.0.send(()).unwrap();
                a.0.send(()).unwrap();
            });
            let result = run(
                [0, 1, 2],
                true,
                |slot| {
                    entered.send(slot).unwrap();
                    receivers[slot]
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap();
                    exited.fetch_add(1, Ordering::SeqCst);
                    if fail && slot == 0 {
                        Err("member refused")
                    } else {
                        Ok(slot)
                    }
                },
                || "worker failed",
            );
            assert_eq!(exited.load(Ordering::SeqCst), 3);
            assert_eq!(
                result,
                if fail {
                    Err("member refused")
                } else {
                    Ok([0, 1, 2])
                }
            );
            controller.join().unwrap();
        });
    }
}

#[test]
fn worker_panic_survives_an_earlier_refusal_and_joins_both_siblings() {
    let finished = AtomicUsize::new(0);
    let panic = std::panic::catch_unwind(|| {
        run(
            [0_u8, 1, 2],
            true,
            |slot| {
                if slot == 1 {
                    std::panic::resume_unwind(Box::new(slot));
                }
                finished.fetch_add(1, Ordering::SeqCst);
                if slot == 0 { Err("refused") } else { Ok(slot) }
            },
            || "worker failed",
        )
    })
    .expect_err("an ordinary refusal must not hide a worker panic");
    assert_eq!(finished.load(Ordering::SeqCst), 2);
    assert_eq!(panic.downcast_ref::<u8>(), Some(&1));
}

#[test]
fn parallel_and_serial_rounds_propagate_the_first_provider_panic() {
    let check = |parallel| {
        let panic = std::panic::catch_unwind(|| {
            run(
                [0_u8, 1, 2],
                parallel,
                |slot| -> Result<(), _> { std::panic::resume_unwind(Box::new(slot)) },
                || "worker failed",
            )
        })
        .expect_err("provider panic must propagate");
        assert_eq!(panic.downcast_ref::<u8>(), Some(&0));
    };
    check(false);
    check(true);
    let limits = norito::DecodeLimits::new(1024, 1024, 1024, 0, 8);
    norito::core::DecodeBudgetContext::new(limits).with(|| check(true));
}

#[test]
fn recovery_and_active_norito_keep_caller_thread_and_short_circuit() {
    let caller = thread::current().id();
    for active in [false, true] {
        let calls = Mutex::new(Vec::new());
        let check = || {
            let result = run(
                [0, 1, 2],
                active,
                |slot| {
                    assert_eq!(thread::current().id(), caller);
                    assert_eq!(norito::core::decode_limits_active(), active);
                    calls.lock().unwrap().push(slot);
                    if slot == 1 { Err("stop") } else { Ok(slot) }
                },
                || "worker failed",
            );
            assert_eq!(result, Err("stop"));
        };
        if active {
            let limits = norito::DecodeLimits::new(1024, 1024, 1024, 0, 8);
            norito::core::DecodeBudgetContext::new(limits).with(check);
        } else {
            check();
        }
        assert_eq!(*calls.lock().unwrap(), [0, 1]);
    }
}
