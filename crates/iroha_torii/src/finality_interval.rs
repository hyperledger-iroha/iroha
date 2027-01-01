//! Request-owned native interval production and exact last-byte response custody.
//!
//! One actual query reservation funds the original Core owner, cooperative stop
//! control and encoded response. No response DTO is copied into another graph.
//! Core retains a prepaid bounded live-graph working set while walking history;
//! the complete original reservation survives physical work. A finished response returns
//! the credit that only its production needed, and the credit of its encoded backing and
//! control corridor survives the last response byte.

use super::*;
use iroha_allocation::ChargedShared;
use iroha_core::{
    state::{FinalityProofIntervalReadError, StateViewError, StateViewWaiter},
    sumeragi::finality::{
        NativeFinalityProofInterval, NativeFinalityProofIntervalError,
        NativeFinalityProofIntervalLimits, ProofDestinationError,
    },
};
use iroha_data_model::sumeragi_finality::{MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof};
use std::{num::NonZeroUsize, sync::atomic::Ordering};

/// First pause before a refused ladder step is tried again. Each consecutive refusal
/// doubles it up to `LADDER_STEP_RETRY_CAP`; any retained step resets it.
const LADDER_STEP_RETRY: Duration = Duration::from_secs(5);
/// Longest pause between attempts at a ladder step that keeps being refused.
const LADDER_STEP_RETRY_CAP: Duration = Duration::from_secs(300);

/// Original outer HTTP deadline, captured before route admission or physical work.
#[derive(Clone, Copy, Debug)]
pub struct RouteExecutionDeadline(pub(crate) Instant);

// The physical worker while it runs; a stop unparks it from a busy State wait.
type WorkerThread = parking_lot::Mutex<Option<std::thread::Thread>>;

struct CancelOnDrop {
    // Retire the charged control before the last original query credit, including
    // an unpolled HTTP future whose native worker has already returned an error.
    flag: ChargedShared<AtomicBool>,
    // A worker parked on a busy State release wakes when its request stops,
    // instead of at that release or the original deadline.
    worker: ChargedShared<WorkerThread>,
    #[cfg(not(all(test, sumeragi_torii_mutation = "TOR3")))]
    _owner: history_producer::HistoryProducerOwner,
}
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.flag.store(true, Ordering::Release);
        if let Some(worker) = self.worker.lock().take() {
            worker.unpark();
        }
    }
}
impl CancelOnDrop {
    fn new(owner: &history_producer::HistoryProducerOwner) -> Result<Self, Error> {
        let mut reservation = owner
            .response_metadata()
            .try_reserve_layouts([
                ChargedShared::<AtomicBool>::allocation_layout(),
                ChargedShared::<WorkerThread>::allocation_layout(),
            ])
            .map_err(|_| native_projection_response::capacity())?;
        let flag = ChargedShared::from_reservation(AtomicBool::new(false), &mut reservation)
            .map_err(|_| native_projection_response::capacity())?;
        ChargedShared::from_reservation(WorkerThread::new(None), &mut reservation)
            .map(|worker| Self {
                flag,
                worker,
                #[cfg(not(all(test, sumeragi_torii_mutation = "TOR3")))]
                _owner: owner.clone(),
            })
            .map_err(|_| native_projection_response::capacity())
    }
}

// Names the worker to its stop control only while `work` runs, so a late stop
// never unparks the next task of the same pooled thread.
struct RunningWorker(ChargedShared<WorkerThread>);
impl RunningWorker {
    fn enter(worker: ChargedShared<WorkerThread>) -> Self {
        *worker.lock() = Some(std::thread::current());
        Self(worker)
    }
}
impl Drop for RunningWorker {
    fn drop(&mut self) {
        self.0.lock().take();
    }
}

/// A single-proof GET with one `X-Iroha-Finality-Wait: next` header may wait
/// for the next committed height for up to 400 ms and half its remaining budget.
/// An optional single-proof read may arrive with the transaction, just before
/// its carrier. At most one already-admitted read in this process can wait for
/// that one publication. The notice confers no trust or right to a response.
static NEXT_PUBLICATION: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

/// At most one opt-in future-height reader waits in this process. Give that
/// reader a head start over optional warmup for the same publication. No
/// proof bytes, state owner or query admission are stored in this slot.
struct ForegroundSlot {
    reader: parking_lot::Mutex<Option<(std::sync::Weak<CoreState>, u64)>>,
    released: tokio::sync::Notify,
}

static FOREGROUND: ForegroundSlot = ForegroundSlot::new();

pub(super) struct ForegroundGuard<'a>(&'a ForegroundSlot);

impl Drop for ForegroundGuard<'_> {
    fn drop(&mut self) {
        self.0.reader.lock().take();
        self.0.released.notify_waiters();
    }
}

impl ForegroundSlot {
    const fn new() -> Self {
        Self {
            reader: parking_lot::Mutex::new(None),
            released: tokio::sync::Notify::const_new(),
        }
    }

    fn register(&self, state: &Arc<CoreState>, height: u64) -> Option<ForegroundGuard<'_>> {
        let mut reader = self.reader.lock();
        if reader.is_some() {
            return None;
        }
        *reader = Some((Arc::downgrade(state), height));
        Some(ForegroundGuard(self))
    }

    /// Only the optional warmer yields. Register before inspecting the marker
    /// so a completing or cancelled HTTP request cannot lose the wakeup.
    /// A notice is never evidence. Only the original verified floor can skip
    /// the step. A stuck reader cannot suppress warmup indefinitely.
    async fn retained_after_reader(&self, state: &CoreState, target: u64) -> bool {
        let mut released = std::pin::pin!(self.released.notified());
        released.as_mut().enable();
        let matching = self.reader.lock().as_ref().is_some_and(|(owner, height)| {
            *height == target && std::ptr::eq(owner.as_ptr(), state)
        });
        if matching {
            let _ = tokio::time::timeout(Duration::from_millis(400), released).await;
        }
        // Include the case where the reader finished just before registration.
        state.finality_ladder_floor(target.saturating_add(1)) >= target
    }
}

async fn wait_if_adjacent(
    state: &CoreState,
    selection: Selection,
    headers: &axum::http::HeaderMap,
    deadline: Instant,
    slots: &tokio::sync::Semaphore,
) {
    let _ = wait_adjacent_with(state, selection, headers, deadline, slots, |_| ()).await;
}

async fn wait_adjacent_with<T>(
    state: &CoreState,
    selection: Selection,
    headers: &axum::http::HeaderMap,
    deadline: Instant,
    slots: &tokio::sync::Semaphore,
    register: impl FnOnce(u64) -> T,
) -> Option<T> {
    let Selection::Single(height) = selection else {
        return None;
    };
    let mut values = headers.get_all("x-iroha-finality-wait").iter();
    if !matches!(values.next(), Some(value) if value.as_bytes() == b"next")
        || values.next().is_some()
        || u64::try_from(state.committed_height())
            .ok()
            .and_then(|tip| tip.checked_add(1))
            != Some(height)
    {
        return None;
    }
    let Ok(_permit) = slots.try_acquire() else {
        return None;
    };
    // The existing route still owns cancellation and both query permits.
    // Reserve at least half its remaining time for the native read and encoding.
    let wait =
        (deadline.saturating_duration_since(Instant::now()) / 2).min(Duration::from_millis(400));
    if wait.is_zero() {
        return None;
    }
    let marker = register(height);
    let _ = tokio::time::timeout(wait, state.wait_for_committed_height(height)).await;
    Some(marker)
}

/// A direct single proof and the prefix ladder can meet at the same publication.
/// The ladder's smaller reservation can temporarily prevent the complete native
/// working set from fitting. Wait for credit inside the existing queue, before
/// starting any producer or allocating proof data.
pub(super) async fn admit_single(
    app: &SharedAppState,
    selection: Selection,
    headers: &axum::http::HeaderMap,
    format: ResponseFormat,
    deadline: Instant,
    queue_deadline: tokio::time::Instant,
    admission: QueryAdmissionPermit,
) -> Result<(QueryAdmissionPermit, Option<ForegroundGuard<'static>>), Response> {
    let route_deadline = tokio::time::Instant::from_std(deadline);
    let until = route_deadline.min(queue_deadline);
    // Waiting for a notice must not pin the entire fanout pool. The caller
    // retains query and heavy admission. The notice itself grants no credit.
    let foreground = wait_adjacent_with(
        &app.state,
        selection,
        headers,
        until.into_std(),
        &NEXT_PUBLICATION,
        |height| FOREGROUND.register(&app.state, height),
    )
    .await
    .flatten();
    if tokio::time::Instant::now() >= until {
        return Err(if tokio::time::Instant::now() >= route_deadline {
            route_timeout_error_response(format)
        } else {
            query_fanout_memory_exhausted()
        });
    }
    let admission = acquire_finite_finality_credit(app, admission, until, true)
        .await
        .map_err(|response| {
            if tokio::time::Instant::now() >= route_deadline {
                route_timeout_error_response(format)
            } else {
                response
            }
        })?;
    Ok((admission, foreground))
}

/// Current single-proof and interval responses share one actual native producer.
#[derive(Clone, Copy, Debug)]
pub enum Selection {
    /// Preserve the existing standalone canonical proof response shape.
    Single(u64),
    /// Retain at most 64 consecutive canonical proofs without another response graph.
    Interval { from: u64, to: u64 },
}
impl Selection {
    /// Exact requested first and final heights for the shared producer.
    pub(crate) fn range(self) -> (u64, u64) {
        match self {
            Self::Single(height) => (height, height),
            Self::Interval { from, to } => (from, to),
        }
    }
    /// Preserve the existing independent admission key for standalone reads.
    pub(crate) fn rate_hint(self) -> &'static str {
        match self {
            Self::Single(_) => "/v1/bridge/finality/{height}",
            Self::Interval { .. } => "/v1/bridge/finality/interval/{from}/{to}",
        }
    }
    /// Charge the actual response against its route's existing egress key.
    pub(crate) fn egress_hint(self) -> &'static str {
        match self {
            Self::Single(_) => "v1/bridge/finality",
            Self::Interval { .. } => "v1/bridge/finality/interval",
        }
    }
}

/// Exact body extent accompanies the already prepaid HTTP source; no collection follows.
pub struct PreparedResponse {
    /// Already admitted canonical body retaining its original query owner.
    pub(crate) response: AxResponse,
    /// Complete encoded HTTP content extent, including canonical outer framing.
    pub(crate) bytes: usize,
}
impl PreparedResponse {
    pub(crate) fn deadline(format: ResponseFormat) -> Self {
        Self {
            response: route_timeout_error_response(format),
            bytes: 0,
        }
    }

    /// Return the query credit that only the production of this response needed, so that a
    /// client that does not read it cannot keep the working set. `memory` is the owner that this
    /// read acquired for itself, or `None` under an inherited one, which other reads still use.
    pub(crate) fn release_working_set(
        mut self,
        app: &AppState,
        memory: Option<QueryFanoutMemoryReservation>,
    ) -> Self {
        // A response without encoded content never owned the reservation.
        if let Some(memory) = memory.filter(|_| self.bytes != 0) {
            let memory = memory.into_delivery(&app.query_fanout_inflight);
            self.response.extensions_mut().insert(memory);
        }
        self
    }
}

fn invalid_interval() -> Error {
    Error::AppQueryValidation {
        code: "invalid_finality_interval",
        message: "Finality intervals require 1 to 64 consecutive positive heights.".to_owned(),
    }
}
// Prepay the worker's busy-State waiter from the request's own control corridor.
pub(crate) fn state_view_waiter(
    owner: &history_producer::HistoryProducerOwner,
) -> Result<StateViewWaiter, Error> {
    let mut reservation = owner
        .response_metadata()
        .try_reserve(StateViewWaiter::allocation_layout())
        .map_err(|_| native_projection_response::capacity())?;
    StateViewWaiter::for_current_thread(&mut reservation)
        .map_err(|_| native_projection_response::capacity())
}
pub(crate) fn source_error(error: FinalityProofIntervalReadError) -> Error {
    use iroha_core::sumeragi::finality::NativeFinalityProofRefusal;

    match error {
        // A waiting read returns Busy only once the request's whole deadline passed.
        FinalityProofIntervalReadError::StateView(StateViewError::Busy(_)) => {
            Error::AppServiceUnavailable {
                code: "finality_history_busy",
                message: "The original State publication has not completed.".to_owned(),
            }
        }
        FinalityProofIntervalReadError::Proof(
            NativeFinalityProofIntervalError::Backing(_)
            | NativeFinalityProofIntervalError::Destination(
                ProofDestinationError::Admission(_)
                | ProofDestinationError::Buffer(_)
                | ProofDestinationError::Key(_),
            ),
        ) => native_projection_response::capacity(),
        FinalityProofIntervalReadError::Proof(NativeFinalityProofIntervalError::Deferred(
            original,
        )) => canonical_history::query_attempt_error(
            iroha_core::execution_attempt::ExecutionAttemptError::Deferred(original),
        ),
        FinalityProofIntervalReadError::Proof(NativeFinalityProofIntervalError::Native(
            NativeFinalityProofRefusal::NotCommitted { .. }
            | NativeFinalityProofRefusal::NotInView { .. }
            | NativeFinalityProofRefusal::MissingCertificate { .. },
        )) => Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::NotFound,
        )),
        error => Error::Query(iroha_data_model::ValidationFail::InternalError(
            error.to_string(),
        )),
    }
}

// Canonical Vec framing borrows the original immutable proofs. Both binary and
// JSON emission use the existing codec's sequence/leaf kernels, never reencoding
// a proof through a copied Vec or constructing an unchecked response authority.
#[derive(Clone, Copy)]
struct BorrowedInterval<'a>(&'a NativeFinalityProofInterval);
impl BorrowedInterval<'_> {
    fn proofs(&self) -> impl ExactSizeIterator<Item = &SumeragiFinalityProof> {
        (0..self.0.len()).map(move |index| self.0.proof(index).expect("immutable interval member"))
    }
}
impl norito::NoritoSchema for BorrowedInterval<'_> {
    fn nominal_name() -> String {
        "iroha_torii::finality_interval::BorrowedInterval<'_>".to_owned()
    }
    fn frame_name() -> String {
        <Vec<SumeragiFinalityProof> as norito::NoritoSchema>::frame_name()
    }
}
impl norito::core::SerializePayload for BorrowedInterval<'_> {
    fn serialize(&self, out: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        norito::core::write_element_sequence::<SumeragiFinalityProof, _>(out, self.proofs())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        norito::core::sequence_encoded_len_hint(self.proofs())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        norito::core::sequence_encoded_len_exact(self.proofs())
    }
}
impl norito::json::JsonSerialize for BorrowedInterval<'_> {
    fn json_serialize(&self, out: &mut String) {
        out.push('[');
        for (index, proof) in self.proofs().enumerate() {
            if index != 0 {
                out.push(',');
            }
            norito::json::JsonSerialize::json_serialize(proof, out);
        }
        out.push(']');
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        out.begin_container()?;
        let result = (|| {
            out.push('[')?;
            for (index, proof) in self.proofs().enumerate() {
                if index != 0 {
                    out.push(',')?;
                }
                norito::json::JsonSerialize::json_serialize_to(proof, out)?;
            }
            out.push(']')
        })();
        out.end_container();
        result
    }
}

/// Produce and encode under the original physical worker, response and deadline owners.
#[cfg(test)]
pub async fn prepare(
    state: Arc<CoreState>,
    selection: Selection,
    format: ResponseFormat,
    admission: QueryAdmissionPermit,
    response_limit: usize,
    deadline: Instant,
) -> Result<PreparedResponse, Error> {
    prepare_for_request(
        None,
        state,
        selection,
        format,
        admission,
        response_limit,
        false,
        deadline,
    )
    .await
}

/// Keep the original owner and deadline across an optional publication wait.
///
/// `reduced_credit` tells that a busy pool gave `admission` less credit than the node configures
/// for this read.
pub(super) async fn prepare_for_request(
    headers: Option<&axum::http::HeaderMap>,
    state: Arc<CoreState>,
    selection: Selection,
    format: ResponseFormat,
    admission: QueryAdmissionPermit,
    response_limit: usize,
    reduced_credit: bool,
    deadline: Instant,
) -> Result<PreparedResponse, Error> {
    let (from, to) = selection.range();
    let from = NonZeroU64::new(from).ok_or_else(invalid_interval)?;
    let to = NonZeroU64::new(to).ok_or_else(invalid_interval)?;
    let owner = history_producer::HistoryProducerOwner::from_admission(&admission)?;
    // A response that exceeds this credit but not the configured limit is a matter of capacity.
    let below_configured_limit = reduced_credit
        && owner
            .response_bytes()
            .min(owner.cold_frames().limit_bytes())
            < response_limit;
    let refusal = |limited: bool, error: Error| {
        if limited {
            native_projection_response::reduced_credit_refusal(error)
        } else {
            error
        }
    };
    // Keep both configured HTTP content and the actual response corridor; neither
    // the interval count nor a native frame-length receipt grants more bytes.
    let response_limit = response_limit.min(owner.response_bytes());
    let limits = NativeFinalityProofIntervalLimits::new(
        from,
        to,
        NonZeroUsize::new(MAX_FINALITY_BLOCK_BYTES).expect("positive canonical block ceiling"),
        NonZeroUsize::new(response_limit).ok_or_else(native_projection_response::capacity)?,
        deadline,
    )
    .map_err(|_| invalid_interval())?;
    if Instant::now() >= deadline {
        return Ok(PreparedResponse::deadline(format));
    }
    if let Some(headers) = headers {
        wait_if_adjacent(&state, selection, headers, deadline, &NEXT_PUBLICATION).await;
        if Instant::now() >= deadline {
            return Ok(PreparedResponse::deadline(format));
        }
    }
    run_with_stop(admission, owner, move |owner, physical_cancel| {
        if Instant::now() >= deadline {
            return Ok(PreparedResponse::deadline(format));
        }
        if physical_cancel.load(Ordering::Acquire) {
            return Err(native_projection_response::capacity());
        }
        // Admit the worker's waiter before the first State capture: a busy publication
        // or reader is waited out within this same deadline and stop control.
        let mut waiter = state_view_waiter(&owner)?;
        let interval = match state.read_finality_proof_interval_waiting(
            &owner.finality_budget()?,
            &limits,
            &physical_cancel,
            &mut waiter,
        ) {
            Ok(interval) => interval,
            Err(FinalityProofIntervalReadError::Proof(
                NativeFinalityProofIntervalError::Deadline
                | NativeFinalityProofIntervalError::Destination(ProofDestinationError::Deadline),
            )) => return Ok(PreparedResponse::deadline(format)),
            // The interval and its source limit were valid above: the proofs exceed the response.
            Err(FinalityProofIntervalReadError::Proof(
                NativeFinalityProofIntervalError::Request,
            )) if below_configured_limit => return Err(native_projection_response::capacity()),
            Err(error) => return Err(refusal(reduced_credit, source_error(error))),
        };
        drop(waiter);
        let encoded = match selection {
            Selection::Single(_) => native_projection_response::encode(
                interval.proof(0).expect("successful singleton interval"),
                format,
                response_limit,
                owner.cold_frames(),
            ),
            Selection::Interval { .. } => native_projection_response::encode(
                &BorrowedInterval(&interval),
                format,
                response_limit,
                owner.cold_frames(),
            ),
        }
        .map_err(|error| refusal(below_configured_limit, error.into()))?;
        // The full outer header and sequence framing were counted before
        // allocation. Core's individual-frame sum is never the HTTP extent.
        let bytes = encoded.as_ref().len();
        drop(interval);
        if Instant::now() >= deadline {
            return Ok(PreparedResponse::deadline(format));
        }
        if physical_cancel.load(Ordering::Acquire) {
            return Err(native_projection_response::capacity());
        }
        let encoded = response_memory_custody::owned(encoded, &owner)
            .map_err(|_| native_projection_response::capacity())?;
        let mut response = response_memory_custody::json(encoded, &owner)
            .map_err(|_| native_projection_response::capacity())?;
        if matches!(format, ResponseFormat::Norito) {
            response.headers_mut().insert(
                axum::http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/x-norito"),
            );
        }
        Ok(PreparedResponse { response, bytes })
    })
    .await
}

/// Keep this node's finite, verified finality ladder warm through its committed tip.
///
/// Retained prefixes are process-local and never persisted: each carries the native
/// authority that its own walk from signed genesis verified. A restarted node starts
/// cold, so its first read near the tip would walk the whole chain, which can outlast
/// the route deadline. From startup on, this worker reads the proof one ladder step
/// above the nearest retained prefix, under its own heavy-query admission and route
/// deadline, including a final partial step to the current tip. It then sleeps until
/// a committed height advances. Every step is
/// an ordinary authenticated read, and client reads resume from each completed one.
pub async fn keep_prefix_ladder_warm(
    app: SharedAppState,
    shutdown: ShutdownSignal,
) -> ToriiCriticalWorkerExit {
    keep_prefix_ladder_warm_in_steps(app, shutdown, CoreState::FINALITY_LADDER_STEP).await
}

async fn keep_prefix_ladder_warm_in_steps(
    app: SharedAppState,
    shutdown: ShutdownSignal,
    step: u64,
) -> ToriiCriticalWorkerExit {
    let started = Instant::now();
    let mut reported = false;
    let mut pause = LADDER_STEP_RETRY;
    loop {
        let tip = u64::try_from(app.state.committed_height()).unwrap_or(u64::MAX);
        let next_height = tip.saturating_add(1);
        let floor = app.state.finality_ladder_floor(next_height);
        if floor >= tip {
            if !reported {
                reported = true;
                iroha_logger::info!(
                    tip,
                    floor,
                    elapsed_ms = started.elapsed().as_millis(),
                    "finality prefix ladder reached the committed tip"
                );
            }
            tokio::select! {
                () = shutdown.receive() => return ToriiCriticalWorkerExit::StoppedByShutdown,
                () = app.state.wait_for_committed_height(next_height) => continue,
            }
        }
        let target = tip.min(floor.saturating_add(step));
        if target == tip {
            // No ladder permits or memory are held here. A failed or cancelled
            // foreground read leaves the original ladder step in place.
            let retained = tokio::select! {
                () = shutdown.receive() => return ToriiCriticalWorkerExit::StoppedByShutdown,
                retained = FOREGROUND.retained_after_reader(&app.state, target) => retained,
            };
            if retained {
                pause = LADDER_STEP_RETRY;
                continue;
            }
        }
        let result = tokio::select! {
            () = shutdown.receive() => return ToriiCriticalWorkerExit::StoppedByShutdown,
            result = ladder_step(&app, target) => result,
        };
        if result.is_ok() && app.state.finality_ladder_floor(next_height) > floor {
            pause = LADDER_STEP_RETRY;
            continue;
        }
        let refusal = result.err().map(|error| error.to_string());
        iroha_logger::warn!(
            height = target,
            retry_ms = pause.as_millis(),
            refusal = refusal.as_deref().unwrap_or("its prefix was not retained"),
            "finality prefix ladder step kept no prefix"
        );
        tokio::select! {
            () = shutdown.receive() => return ToriiCriticalWorkerExit::StoppedByShutdown,
            () = tokio::time::sleep(pause) => {}
        }
        pause = (pause * 2).min(LADDER_STEP_RETRY_CAP);
    }
}

// One ordinary authenticated single-proof read; its lasting effect is the retained prefix.
async fn ladder_step(app: &SharedAppState, height: u64) -> Result<(), Error> {
    let selection = Selection::Single(height);
    let height = NonZeroU64::new(height).ok_or_else(invalid_interval)?;
    let deadline = Instant::now() + route_timeout_for_path(selection.rate_hint());
    let mut admission = acquire_query_admission(app.as_ref(), true).await?;
    if admission.fanout_memory.is_none() {
        admission.fanout_memory = Some(
            try_acquire_bodyless_finality_memory(app)
                .map_err(|_| native_projection_response::capacity())?,
        );
    }
    let owner = history_producer::HistoryProducerOwner::from_admission(&admission)?;
    let response_limit = app
        .torii_proxy_max_response_bytes
        .min(owner.response_bytes());
    let limits = NativeFinalityProofIntervalLimits::new(
        height,
        height,
        NonZeroUsize::new(MAX_FINALITY_BLOCK_BYTES).expect("positive canonical block ceiling"),
        NonZeroUsize::new(response_limit).ok_or_else(native_projection_response::capacity)?,
        deadline,
    )
    .map_err(|_| invalid_interval())?;
    let state = Arc::clone(&app.state);
    run_with_stop(admission, owner, move |owner, cancelled| {
        let mut waiter = state_view_waiter(&owner)?;
        state
            .read_finality_proof_interval_waiting(
                &owner.finality_budget()?,
                &limits,
                &cancelled,
                &mut waiter,
            )
            .map(drop)
            .map_err(source_error)
    })
    .await
}

/// Run finite native proof production under one physical admission and cancellation owner.
pub async fn run_with_stop<T, F>(
    admission: QueryAdmissionPermit,
    owner: history_producer::HistoryProducerOwner,
    work: F,
) -> Result<T, Error>
where
    T: Send + 'static,
    F: FnOnce(
            history_producer::HistoryProducerOwner,
            ChargedShared<AtomicBool>,
        ) -> Result<T, Error>
        + Send
        + 'static,
{
    let cancelled = CancelOnDrop::new(&owner)?;
    let physical_cancel = cancelled.flag.clone();
    let running = cancelled.worker.clone();
    let worker = crate::panic_recovery::spawn_blocking_recoverable(move || {
        // The blocking task retains every original permit through actual completion,
        // even if the HTTP future disappears. Core owns its prepaid graph phases;
        // entering the generic cumulative history scope here would debit freed
        // ancestors forever. Physical admission and inherited scopes remain intact.
        let _admission = admission;
        let _running = RunningWorker::enter(running);
        owner.physical_scope(|| work(owner.clone(), physical_cancel))
    });
    let result = crate::panic_recovery::join_recoverable(worker)
        .await
        .map_err(|_| {
            Error::Query(iroha_data_model::ValidationFail::InternalError(
                "finite finality interval worker failed".to_owned(),
            ))
        })?;
    // On cancellation this guard is dropped with the HTTP future. The physical
    // worker keeps the original flag and every admission permit until it retires.
    drop(cancelled);
    result
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub use tests::maximum_paid_chain_for_testing;
