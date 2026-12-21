//! Caller-executed payment waits retain admission through actual native worker teardown.
//!
//! Cancellation only requests observation cancellation. This module never detaches a
//! runtime or promises prompt wait completion: Tokio's blocking workers must finish
//! before an accepted call returns its original pool and concurrency admission.

use std::{
    future::Future,
    num::NonZeroUsize,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use iroha_allocation::AllocationBudget;
use iroha_payment::{
    client::{
        NativePaymentError, NativePaymentRecovery, NativePaymentReturnRecovery,
        VerifiedPaymentReceipt, VerifiedPaymentReturn,
    },
    workflow::WorkflowProgressV1,
};
use tokio::sync::watch;

/// Closed native result owners share only local wait/cancellation custody.
/// Move each verified receipt into its final shared owner before crossing the wait.
pub(super) enum Recovery {
    Payment {
        receipt: Option<Arc<VerifiedPaymentReceipt>>,
        carrier: Option<WorkflowProgressV1>,
    },
    FullReturn {
        receipt: Option<Arc<VerifiedPaymentReturn>>,
        carrier: Option<WorkflowProgressV1>,
    },
}
impl From<NativePaymentRecovery> for Recovery {
    fn from(result: NativePaymentRecovery) -> Self {
        Self::Payment {
            receipt: result.receipt.map(Arc::new),
            carrier: result.carrier,
        }
    }
}
impl From<NativePaymentReturnRecovery> for Recovery {
    fn from(result: NativePaymentReturnRecovery) -> Self {
        Self::FullReturn {
            receipt: result.receipt.map(Arc::new),
            carrier: result.carrier,
        }
    }
}
pub(super) type OriginalFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
#[cfg(test)]
pub(super) type PaymentFuture = OriginalFuture<Result<Recovery, NativePaymentError>>;

/// Original result or explicit observation cancellation; neither invents a ledger outcome.
pub(super) enum WaitOutcome<T = Result<Recovery, NativePaymentError>> {
    Native(T),
    Cancelled,
}

/// Local bridge refusal. Runtime startup errors retain their original source.
#[derive(Debug)]
pub(crate) enum WaitError {
    Admission,
    Consumed,
    Poisoned,
    NestedRuntime,
    Runtime(std::io::Error),
}

/// One finite concurrency owner shared by all original session calls.
pub(super) struct WaitBudget {
    maximum: NonZeroUsize,
    in_use: AtomicUsize,
}
impl WaitBudget {
    pub(super) fn new(maximum: NonZeroUsize) -> Arc<Self> {
        Arc::new(Self {
            maximum,
            in_use: AtomicUsize::new(0),
        })
    }
    fn reserve(self: &Arc<Self>) -> Result<WaitPermit, WaitError> {
        self.in_use
            .try_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                (value < self.maximum.get()).then(|| value + 1)
            })
            .map_err(|_| WaitError::Admission)?;
        Ok(WaitPermit(self.clone()))
    }
}
struct WaitPermit(Arc<WaitBudget>);
impl Drop for WaitPermit {
    fn drop(&mut self) {
        self.0.in_use.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Accepted original future. Wrapper closure is not cancellation authority.
/// The caller's blocking executor retains this Arc until `wait` actually finishes.
pub(super) struct OriginalCall<T> {
    future: Mutex<Option<OriginalFuture<T>>>,
    cancellation: watch::Sender<bool>,
    blocking_workers: NonZeroUsize,
    _pool: AllocationBudget,
    _permit: WaitPermit,
}
/// Shared and linked payments retain their exact native result/error type.
pub(super) type PaymentCall = OriginalCall<Result<Recovery, NativePaymentError>>;

impl<T: Send + 'static> OriginalCall<T> {
    /// Reserve finite admission before publishing an accepted call handle.
    pub(super) fn new(
        future: OriginalFuture<T>,
        budget: &Arc<WaitBudget>,
        pool: AllocationBudget,
        blocking_workers: NonZeroUsize,
    ) -> Result<Arc<Self>, WaitError> {
        let permit = budget.reserve()?;
        Ok(Arc::new(Self {
            future: Mutex::new(Some(future)),
            cancellation: watch::channel(false).0,
            blocking_workers,
            _pool: pool,
            _permit: permit,
        }))
    }
    /// Request cancellation without waiting or dropping any original owner.
    pub(super) fn cancel(&self) {
        self.cancellation.send_replace(true);
    }

    /// Execute once on the caller's explicitly supplied blocking executor.
    /// Cancellation may finish observation before an already accepted blocking worker;
    /// runtime teardown joins that worker before this method returns.
    pub(super) fn wait(self: &Arc<Self>) -> Result<WaitOutcome<T>, WaitError> {
        // C/JNI callers supply ordinary executor threads. Do not panic by nesting
        // block_on when an in-process Rust caller supplies a Tokio worker instead.
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(WaitError::NestedRuntime);
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(self.blocking_workers.get())
            .build()
            .map_err(WaitError::Runtime)?;
        let future = self
            .future
            .lock()
            .map_err(|_| WaitError::Poisoned)?
            .take()
            .ok_or(WaitError::Consumed)?;
        // A live sender stays in the wait, independently of the registry/wrapper.
        let sender = self.cancellation.clone();
        let mut receiver = sender.subscribe();
        let outcome = runtime.block_on(async move {
            tokio::select! {
                biased;
                _ = receiver.wait_for(|cancelled| *cancelled) => WaitOutcome::Cancelled,
                result = future => WaitOutcome::Native(result),
            }
        });
        // Explicitly join before releasing the accepted Arc/pool/permit. Never use
        // shutdown_background or a timeout that would orphan funded blocking work.
        drop(runtime);
        drop(sender);
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn empty_recovery_preserves_the_operation_kind_without_creating_a_receipt() {
        assert!(matches!(
            Recovery::from(NativePaymentRecovery {
                carrier: None,
                receipt: None,
            }),
            Recovery::Payment {
                carrier: None,
                receipt: None
            }
        ));
        assert!(matches!(
            Recovery::from(NativePaymentReturnRecovery {
                carrier: None,
                receipt: None,
            }),
            Recovery::FullReturn {
                carrier: None,
                receipt: None
            }
        ));
    }

    #[test]
    fn cancel_and_parent_close_keep_original_admission_until_blocking_worker_finishes() {
        let (started, did_start) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let (observed_cancel, cancelled) = mpsc::channel();
        struct Dropped(mpsc::Sender<()>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.send(()).unwrap();
            }
        }
        let pool = AllocationBudget::new(4096);
        let bytes =
            iroha_payment::workflow::WorkflowBytes::copy_from(&[7; 256], 256, &pool).unwrap();
        let original_charge = pool.reserved_bytes();
        assert!(original_charge >= 256);
        let future: PaymentFuture = Box::pin(async move {
            let _observe = Dropped(observed_cancel);
            let _worker = tokio::task::spawn_blocking(move || {
                started.send(()).unwrap();
                released.recv().unwrap();
                assert_eq!(bytes.as_ref(), &[7; 256]);
            });
            std::future::pending().await
        });
        let budget = WaitBudget::new(NonZeroUsize::new(1).unwrap());
        let call =
            PaymentCall::new(future, &budget, pool.clone(), NonZeroUsize::new(1).unwrap()).unwrap();
        let original = Arc::downgrade(&call);
        let accepted = call.clone();
        let (finished, completion) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let outcome = accepted.wait().unwrap();
            drop(accepted);
            finished
                .send(matches!(outcome, WaitOutcome::Cancelled))
                .unwrap();
        });
        did_start.recv_timeout(Duration::from_secs(5)).unwrap();
        call.cancel();
        drop(call); // Closing the registry/managed wrapper does not detach accepted work.
        cancelled.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(original.upgrade().is_some());
        assert_eq!(budget.in_use.load(Ordering::Acquire), 1);
        assert_eq!(pool.reserved_bytes(), original_charge);
        assert!(matches!(budget.reserve(), Err(WaitError::Admission)));
        assert!(matches!(
            completion.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        release.send(()).unwrap();
        assert!(completion.recv_timeout(Duration::from_secs(5)).unwrap());
        worker.join().unwrap();
        assert!(original.upgrade().is_none());
        assert_eq!(pool.reserved_bytes(), 0);
        assert_eq!(budget.in_use.load(Ordering::Acquire), 0);
        assert!(budget.reserve().is_ok());
    }

    #[test]
    fn pre_cancel_never_polls_and_completed_call_is_single_use() {
        let budget = WaitBudget::new(NonZeroUsize::new(1).unwrap());
        let call = PaymentCall::new(
            Box::pin(async { panic!("pre-cancel cannot authorize polling") }),
            &budget,
            AllocationBudget::new(4096),
            NonZeroUsize::new(1).unwrap(),
        )
        .unwrap();
        call.cancel();
        assert!(matches!(call.wait().unwrap(), WaitOutcome::Cancelled));
        assert!(matches!(call.wait(), Err(WaitError::Consumed)));
        drop(call);
        assert_eq!(budget.in_use.load(Ordering::Acquire), 0);
    }
    #[test]
    fn second_native_result_type_preserves_exact_owner_without_erasure_or_copy() {
        let pool = AllocationBudget::new(4096);
        let bytes =
            iroha_payment::workflow::WorkflowBytes::copy_from(&[23; 128], 128, &pool).unwrap();
        let pointer = bytes.as_ref().as_ptr();
        let charged = pool.reserved_bytes();
        let budget = WaitBudget::new(NonZeroUsize::new(1).unwrap());
        let original = OriginalCall::new(
            Box::pin(async move { (17_u32, bytes) }),
            &budget,
            pool.clone(),
            NonZeroUsize::new(1).unwrap(),
        )
        .unwrap();
        let WaitOutcome::Native((tag, retained)) = original.wait().unwrap() else {
            panic!("no cancellation was requested");
        };
        assert_eq!(tag, 17);
        assert_eq!(retained.as_ref().as_ptr(), pointer);
        assert_eq!(pool.reserved_bytes(), charged);
        assert!(matches!(original.wait(), Err(WaitError::Consumed)));
        drop(original);
        assert_eq!(budget.in_use.load(Ordering::Acquire), 0);
        assert_eq!(pool.reserved_bytes(), charged);
        drop(retained);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}
