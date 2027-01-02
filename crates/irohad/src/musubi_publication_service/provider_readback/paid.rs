//! One physical, authenticated CAR transfer per generated publication backend.
//!
//! A signed token can cover many separately admitted ranges. Each transport request
//! has its own deadline. An HTTP poll must never restart the complete transfer.
use super::{
    AuthenticatedReadbackSourceV1, CarBuildPlan, GeneratedReadbackRenewalV1,
    MusubiProviderReadbackRequestV1 as Request, MusubiProviderReadbackResponseV1 as Response,
    MusubiPublicationServiceBackendErrorV1 as Error, OpenCar, ReadMode, ReadbackCoreV1, finish_car,
    open_car, verify_complete_readback,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct PaidReadback {
    // Acknowledgements reserve the next collection turn only within their own location.
    // They never establish authority, complete a request or extend a token's expiry.
    waiting: Option<(Request, Instant)>,
    transfer: Option<Transfer>,
    // No CAR bytes remain here. This receipt still needs a new current-target check.
    verified: Option<(Request, Response, Instant)>,
}

struct Transfer {
    owner: Request,
    last_poll: Instant,
    plan: CarBuildPlan,
    cancelled: Arc<AtomicBool>,
    renewal: Option<GeneratedReadbackRenewalV1>,
    worker: Option<thread::JoinHandle<thread::Result<super::CarBytes>>>,
    finished: Arc<std::sync::OnceLock<Instant>>,
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() {
            // The reader in turn closes the bounded channel and joins its producer.
            let _ = crate::panic_recovery::join_thread_recoverable(worker);
        }
    }
}

impl Transfer {
    fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        // Unpark a producer waiting for an owner poll before joining its consumer.
        drop(self.renewal.take());
    }

    fn start(
        owner: Request,
        plan: CarBuildPlan,
        opened: OpenCar,
        renewal: Option<GeneratedReadbackRenewalV1>,
    ) -> Result<Self, Error> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let finished = Arc::new(std::sync::OnceLock::new());
        let end = Arc::clone(&finished);
        let worker = crate::panic_recovery::spawn_thread_recoverable(
            thread::Builder::new().name("musubi-paid-readback".into()),
            move || {
                let bytes = opened.drain(|| stop.load(Ordering::Acquire));
                let _ = end.set(Instant::now());
                bytes
            },
        )
        .map_err(|_| Error::Retryable)?;
        Ok(Self {
            owner,
            last_poll: Instant::now(),
            plan,
            cancelled,
            renewal,
            worker: Some(worker),
            finished,
        })
    }
}

impl PaidReadback {
    // A cancelled reader can still have a native discovery in flight. Its
    // consumer joins that producer before the physical slot becomes reusable.
    pub(super) fn renewal(&self) -> Result<Option<&GeneratedReadbackRenewalV1>, Error> {
        let Some(transfer) = &self.transfer else {
            return Ok(None);
        };
        if transfer.cancelled.load(Ordering::Acquire)
            && transfer
                .worker
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
        {
            return Err(Error::Retryable);
        }
        Ok(transfer.renewal.as_ref())
    }

    pub(super) fn reject_target(&mut self, request: &Request) {
        self.verified.take_if(|(owner, _, _)| owner == request);
        if let Some(transfer) = self.transfer.as_mut()
            && &transfer.owner == request
        {
            transfer.cancel();
        }
    }

    /// A second provider is free to prove its current target, but it cannot claim
    /// the first provider's acknowledgement. A missing collector cannot reserve
    /// priority forever. Repeated acknowledgements never refresh this interval.
    pub(super) fn reserved(&self, request: &Request, grace: Duration) -> bool {
        self.waiting.as_ref().is_some_and(|(owner, started)| {
            owner.operation_id == request.operation_id
                && owner.location == request.location
                && owner.provider != request.provider
                && started.elapsed() < grace
        })
    }

    // Take before fallible discovery. A refusal must allow another provider to run.
    pub(super) fn take_priority(&mut self, request: &Request) -> Option<Instant> {
        self.waiting
            .take_if(|(owner, _)| owner == request)
            .map(|(_, start)| start)
    }

    pub(super) fn acknowledge(&mut self, request: &Request, priority: Option<Instant>) {
        self.waiting = Some((request.clone(), priority.unwrap_or_else(Instant::now)));
    }

    pub(super) fn after_validation(
        &mut self,
        owner: &Request,
        response: Response,
        validation: Result<(), Error>,
    ) -> Result<Response, Error> {
        match validation {
            Ok(()) => Ok(response),
            Err(Error::Retryable) => {
                self.verified = Some((owner.clone(), response, Instant::now()));
                Err(Error::Retryable)
            }
            Err(error) => Err(error),
        }
    }

    /// Take only after another independently authenticated current-target check.
    pub(super) fn take_verified(&mut self, request: &Request, grace: Duration) -> Option<Response> {
        if self
            .verified
            .as_ref()
            .is_some_and(|(_, _, saved)| saved.elapsed() >= grace)
        {
            self.verified = None;
        }
        self.verified
            .take_if(|(owner, _, _)| owner == request)
            .map(|(_, response, _)| response)
    }

    /// Called after authenticating this exact request and checking its current target.
    /// An unrelated request can retire only an abandoned, fully joined transfer.
    pub(super) fn collect<S: AuthenticatedReadbackSourceV1>(
        &mut self,
        core: &mut ReadbackCoreV1<S>,
        request: &Request,
        grace: Duration,
    ) -> Option<Result<Response, Error>> {
        let transfer = self.transfer.as_mut()?;
        let mine = &transfer.owner == request;
        if !transfer
            .worker
            .as_ref()
            .expect("active transfer owns worker")
            .is_finished()
        {
            if mine && !transfer.cancelled.load(Ordering::Acquire) {
                transfer.last_poll = Instant::now();
                if let Some(renewal) = &transfer.renewal {
                    renewal.poll();
                }
            } else if !mine && transfer.last_poll.elapsed() >= grace {
                // No authorized collector for an entire request interval. Retain physical
                // ownership until the original worker and its producer have both stopped.
                transfer.cancel();
            }
            return Some(Err(
                if mine && !transfer.cancelled.load(Ordering::Acquire) {
                    Error::ReadbackPending
                } else {
                    Error::Retryable
                },
            ));
        }
        if !mine
            && !transfer.cancelled.load(Ordering::Acquire)
            && transfer
                .finished
                .get()
                .is_some_and(|end| end.elapsed() < grace)
        {
            return Some(Err(Error::Retryable));
        }
        let mut transfer = self.transfer.take().expect("checked above");
        let result = crate::panic_recovery::join_thread_recoverable(
            transfer.worker.take().expect("active worker"),
        );
        if !mine || transfer.cancelled.load(Ordering::Acquire) {
            let _ = core.source.take_stream_failure();
            if mine {
                return Some(Err(Error::Retryable));
            }
            return None;
        }
        let result = result
            .map_err(|_| Error::Permanent)
            .and_then(|bytes| finish_car(&mut core.source, bytes))
            .and_then(|car| verify_complete_readback(request, &transfer.plan, &car));
        if matches!(result, Err(Error::ReadbackPending)) {
            // A later chunk may require a separately acknowledged session.
            self.acknowledge(request, None);
        }
        Some(result)
    }

    pub(super) fn start<S: AuthenticatedReadbackSourceV1>(
        &mut self,
        core: &mut ReadbackCoreV1<S>,
        request: &Request,
        plan: CarBuildPlan,
        priority: Option<Instant>,
    ) -> Result<Response, Error> {
        if self.transfer.is_some() {
            return Err(Error::Retryable);
        }
        let opened = open_car(&mut core.source, request, &plan, ReadMode::GeneratedWorker);
        if matches!(opened, Err(Error::ReadbackPending)) {
            self.acknowledge(request, priority);
            return Err(Error::ReadbackPending);
        }
        // Only a successfully opened authenticated reader can acquire this slot.
        let (reader, renewal) = opened?;
        self.transfer = Some(Transfer::start(request.clone(), plan, reader, renewal)?);
        Err(Error::ReadbackPending)
    }

    pub(super) fn has_transfer(&self) -> bool {
        self.transfer.is_some() || self.verified.is_some()
    }
}
