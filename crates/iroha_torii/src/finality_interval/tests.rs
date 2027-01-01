//! Genuine public source, charged response framing and detached physical-worker controls.

#[path = "maximum_payment.rs"]
mod maximum_payment;

pub use maximum_payment::paid_chain as maximum_paid_chain_for_testing;

use super::*;
use iroha_core::{
    state::World,
    sumeragi::{
        finality::build_proof,
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};
use tower::ServiceExt as _;

#[test]
fn finite_finality_heapless_rejections_preserve_missing_and_invalid_classification() {
    use iroha_core::sumeragi::finality::NativeFinalityProofRefusal as Refusal;

    for missing in [
        Refusal::NotCommitted { height: 49 },
        Refusal::NotInView { height: 49 },
        Refusal::MissingCertificate { height: 49 },
    ] {
        let error = source_error(FinalityProofIntervalReadError::Proof(
            NativeFinalityProofIntervalError::Native(missing),
        ));
        assert!(matches!(
            error,
            Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                iroha_data_model::query::error::QueryExecutionFail::NotFound
            ))
        ));
    }
    for invalid in [
        Refusal::Malformed { height: 49 },
        Refusal::Committee { height: 49 },
        Refusal::HeaderMismatch { height: 49 },
    ] {
        let error = source_error(FinalityProofIntervalReadError::Proof(
            NativeFinalityProofIntervalError::Native(invalid),
        ));
        assert!(matches!(
            error,
            Error::Query(iroha_data_model::ValidationFail::InternalError(_))
        ));
    }
}

#[test]
fn borrowed_interval_identity_projects_only_its_root_to_the_owned_sequence() {
    use norito::{NoritoSchema as _, schema::identity::frame_hash};

    assert_eq!(
        BorrowedInterval::nominal_name(),
        "iroha_torii::finality_interval::BorrowedInterval<'_>"
    );
    assert_ne!(
        BorrowedInterval::nominal_name(),
        Vec::<SumeragiFinalityProof>::nominal_name()
    );
    assert_eq!(
        BorrowedInterval::frame_name(),
        Vec::<SumeragiFinalityProof>::frame_name()
    );
    assert_eq!(
        frame_hash::<BorrowedInterval<'_>>(),
        frame_hash::<Vec<SumeragiFinalityProof>>()
    );
    assert_ne!(
        frame_hash::<Option<BorrowedInterval<'_>>>(),
        frame_hash::<Option<Vec<SumeragiFinalityProof>>>()
    );
}

fn admission() -> (
    QueryAdmissionPermit,
    ByteWeightedMemoryPool,
    Arc<tokio::sync::Semaphore>,
) {
    let working = 48_000_000;
    let pool = ByteWeightedMemoryPool::new(working).unwrap();
    let reservation = QueryFanoutMemoryReservation::from_admitted_fanout(
        pool.try_acquire_parts([working as u64]).unwrap(),
        QueryFanoutMemoryEnvelope::for_bodyless_finality(working).unwrap(),
        pool.generation(),
    )
    .unwrap();
    let query = Arc::new(tokio::sync::Semaphore::new(1));
    (
        QueryAdmissionPermit {
            _query: Arc::clone(&query).try_acquire_owned().unwrap(),
            heavy: None,
            body: None,
            fanout_memory: Some(reservation),
        },
        pool,
        query,
    )
}
#[test]
fn query_admission_retires_original_resources_before_waking_next_worker() {
    use std::task::{Context, Poll, Wake, Waker};

    struct ObserveWake {
        pool: ByteWeightedMemoryPool,
        metadata: iroha_allocation::AllocationBudget,
        heavy: Arc<tokio::sync::Semaphore>,
        body: Arc<tokio::sync::Semaphore>,
        observed: std::sync::atomic::AtomicU8,
    }
    impl Wake for ObserveWake {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            // Semaphore release invokes this synchronously. Observe the actual
            // retirement boundary without sleeps, thread scheduling or a retry.
            let state = u8::from(self.pool.available_bytes() == 48_000_000)
                | (u8::from(self.metadata.reserved_bytes() == 0) << 1)
                | (u8::from(self.heavy.available_permits() == 1) << 2)
                | (u8::from(self.body.available_permits() == 1) << 3);
            self.observed.store(state, Ordering::SeqCst);
        }
    }

    let (mut admission, pool, query) = admission();
    let heavy = Arc::new(tokio::sync::Semaphore::new(1));
    let body = Arc::new(tokio::sync::Semaphore::new(1));
    admission.heavy = Some(Arc::clone(&heavy).try_acquire_owned().unwrap());
    admission.body = Some(Arc::clone(&body).try_acquire_owned().unwrap());
    let owner = history_producer::HistoryProducerOwner::from_admission(&admission).unwrap();
    let metadata = owner.response_metadata().clone();
    drop(owner);
    assert_eq!(pool.available_bytes(), 0);
    assert!(metadata.reserved_bytes() > 0);
    let observed = Arc::new(ObserveWake {
        pool: pool.clone(),
        metadata,
        heavy,
        body,
        observed: std::sync::atomic::AtomicU8::new(u8::MAX),
    });
    let waker = Waker::from(Arc::clone(&observed));
    let mut context = Context::from_waker(&waker);
    let mut next = Box::pin(Arc::clone(&query).acquire_owned());
    assert!(std::future::Future::poll(next.as_mut(), &mut context).is_pending());
    drop(admission);
    let next_permit = match std::future::Future::poll(next.as_mut(), &mut context) {
        Poll::Ready(Ok(permit)) => permit,
        _ => panic!("the original query permit must wake its actual next worker"),
    };
    drop(next_permit);
    drop(next);
    assert_eq!(
        observed.observed.load(Ordering::SeqCst),
        0b1111,
        "query wake must follow native allocation, byte credit, body and heavy permit retirement",
    );
    assert_eq!(query.available_permits(), 1);
    assert_eq!(pool.available_bytes(), 48_000_000);
}

#[inline(never)]
fn chain() -> CertifiedTestChain {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000)).unwrap();
    while chain.height() < 4 {
        chain.commit(Vec::new());
    }
    chain
}
fn deadline() -> Instant {
    Instant::now() + route_timeout_for_path("/v1/bridge/finality/interval/1/4")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn single_and_interval_responses_keep_original_charged_bytes_and_query_credit_through_last_slice()
 {
    let chain = chain();
    let expected = (1..=4)
        .map(|height| build_proof(&chain.state().view(), height).unwrap())
        .collect::<Vec<_>>();
    for selection in [Selection::Single(4), Selection::Interval { from: 1, to: 4 }] {
        let (admission, pool, query) = admission();
        let owner = history_producer::HistoryProducerOwner::from_admission(&admission).unwrap();
        let frames = owner.cold_frames().clone();
        let limit = owner.response_bytes();
        drop(owner);
        let prepared = prepare(
            Arc::clone(chain.state()),
            selection,
            ResponseFormat::Norito,
            admission,
            limit,
            deadline(),
        )
        .await
        .unwrap();
        assert_eq!(prepared.response.status(), StatusCode::OK);
        let extent = match selection {
            Selection::Single(_) => norito::canonical_frame_len(&expected[3]).unwrap(),
            Selection::Interval { .. } => norito::canonical_frame_len(&expected).unwrap(),
        };
        assert_eq!(prepared.bytes, extent);
        assert_eq!(
            frames.reserved_bytes(),
            prepared.bytes,
            "only the exact canonical response remains after the physical prefix/DTO owners retire"
        );
        assert_eq!(
            query.available_permits(),
            1,
            "physical CPU admission retires at worker completion"
        );
        let bytes = axum::body::to_bytes(prepared.response.into_body(), limit)
            .await
            .unwrap();
        match selection {
            Selection::Single(_) => assert_eq!(
                norito::decode_canonical::<SumeragiFinalityProof>(&bytes).unwrap(),
                expected[3]
            ),
            Selection::Interval { .. } => assert_eq!(
                norito::decode_canonical::<Vec<SumeragiFinalityProof>>(&bytes).unwrap(),
                expected
            ),
        }
        let last = bytes.slice(..);
        drop(bytes);
        assert!(
            pool.try_acquire_parts([48_000_000]).is_none(),
            "single and interval last response slices must retain the actual original query memory credit"
        );
        assert!(frames.reserved_bytes() > 0);
        drop(last);
        assert_eq!(frames.reserved_bytes(), 0);
        assert!(pool.try_acquire_parts([48_000_000]).is_some());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interval_route_uses_real_state_and_counts_complete_outer_framing_for_both_formats() {
    let chain = chain();
    let expected = (1..=4)
        .map(|height| build_proof(&chain.state().view(), height).unwrap())
        .collect::<Vec<_>>();
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    let router = axum::Router::new()
        .route(
            iroha_torii_shared::route_catalog::sumeragi::BRIDGE_FINALITY_INTERVAL.path(),
            axum::routing::get(handler_bridge_finality_interval),
        )
        .route(
            iroha_torii_shared::route_catalog::sumeragi::BRIDGE_FINALITY.path(),
            axum::routing::get(handler_bridge_finality_proof),
        )
        .layer(axum::middleware::from_fn(enforce_route_timeout))
        .with_state(app);
    for format in [ResponseFormat::Norito, ResponseFormat::Json] {
        let request = axum::http::Request::builder()
            .uri("/v1/bridge/finality/interval/1/4")
            .header(
                axum::http::header::ACCEPT,
                match format {
                    ResponseFormat::Norito => "application/x-norito",
                    ResponseFormat::Json => "application/json",
                },
            )
            .body(Body::empty())
            .unwrap();
        let mut request = request;
        request
            .extensions_mut()
            .insert(crate::loopback_connect_info());
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap();
        match format {
            ResponseFormat::Norito => assert_eq!(
                norito::decode_canonical::<Vec<SumeragiFinalityProof>>(&bytes).unwrap(),
                expected
            ),
            ResponseFormat::Json => assert_eq!(
                norito::json::from_slice::<Vec<SumeragiFinalityProof>>(&bytes).unwrap(),
                expected
            ),
        }
        // These zero-copy response bytes still retain the first native request's
        // original reservation. Retire that response before admitting another one.
        drop(bytes);
        let mut request = axum::http::Request::builder()
            .uri("/v1/bridge/finality/4")
            .header(
                axum::http::header::ACCEPT,
                match format {
                    ResponseFormat::Norito => "application/x-norito",
                    ResponseFormat::Json => "application/json",
                },
            )
            .body(Body::empty())
            .unwrap();
        request
            .extensions_mut()
            .insert(crate::loopback_connect_info());
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap();
        let actual = match format {
            ResponseFormat::Norito => {
                norito::decode_canonical::<SumeragiFinalityProof>(&bytes).unwrap()
            }
            ResponseFormat::Json => {
                norito::json::from_slice::<SumeragiFinalityProof>(&bytes).unwrap()
            }
        };
        assert_eq!(
            actual, expected[3],
            "the single-proof route must use the same funded native producer without changing its standalone schema"
        );
    }
}

/// A busy pool gives a proof read less credit, and so a smaller response bound. The same read can be
/// served later, so its client must see the refusal that clients repeat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proof_above_the_bound_of_reduced_credit_is_refused_as_capacity() {
    let is_capacity = |error: &Error| {
        matches!(
            error,
            Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                iroha_data_model::query::error::QueryExecutionFail::CapacityLimit
            ))
        )
    };
    let chain = chain();
    let proofs = vec![build_proof(&chain.state().view(), 1).unwrap()];
    let single = norito::canonical_frame_len(&proofs[0]).unwrap();
    let interval = norito::canonical_frame_len(&proofs).unwrap();
    // The proof itself exceeds the first bound, and only its sequence frame the second.
    for bound in [single - 1, interval - 1] {
        for reduced_credit in [true, false] {
            let working = 48_000_000;
            let (mut admission, pool, _query) = admission();
            admission.fanout_memory = None;
            let mut envelope = QueryFanoutMemoryEnvelope::for_bodyless_finality(working).unwrap();
            envelope.final_body_bytes = bound;
            admission.fanout_memory = Some(
                QueryFanoutMemoryReservation::from_admitted_fanout(
                    pool.try_acquire_parts([working as u64]).unwrap(),
                    envelope,
                    pool.generation(),
                )
                .unwrap(),
            );
            let error = prepare_for_request(
                None,
                Arc::clone(chain.state()),
                Selection::Interval { from: 1, to: 1 },
                ResponseFormat::Norito,
                admission,
                16 * 1024 * 1024,
                reduced_credit,
                deadline(),
            )
            .await
            .err()
            .expect("the response exceeds the bound of its credit");
            // A bound that the node configures stays a final refusal.
            assert_eq!(
                is_capacity(&error),
                reduced_credit,
                "bound {bound}: {error}"
            );
            assert!(pool.try_acquire_parts([working as u64]).is_some());
        }
    }
    let target = Error::HistoryReadExceedsBudget {
        resource: "bytes",
        required: 2,
        limit: 1,
    };
    assert!(is_capacity(
        &native_projection_response::reduced_credit_refusal(target)
    ));
    let other = native_projection_response::reduced_credit_refusal(invalid_interval());
    assert!(matches!(other, Error::AppQueryValidation { .. }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interval_outer_frame_refusal_has_no_partial_body_and_refunds_original_destination() {
    let chain = chain();
    let expected = vec![build_proof(&chain.state().view(), 1).unwrap()];
    let extent = norito::canonical_frame_len(&expected).unwrap();
    let (admission, pool, _) = admission();
    let owner = history_producer::HistoryProducerOwner::from_admission(&admission).unwrap();
    let frames = owner.cold_frames().clone();
    drop(owner);
    let result = prepare(
        Arc::clone(chain.state()),
        Selection::Interval { from: 1, to: 1 },
        ResponseFormat::Norito,
        admission,
        extent - 1,
        deadline(),
    )
    .await;
    let error = result
        .err()
        .expect("outer canonical header and sequence exceed the original response admission");
    // Exceeding the fixed response contract is terminal, unlike an occupied
    // allocation pool. Preserve the exact outer-frame demand and limit.
    let Error::Query(iroha_data_model::ValidationFail::QueryFailed(
        iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
    )) = error
    else {
        panic!("fixed outer-frame limit lost its original classification: {error}");
    };
    assert_eq!(
        message,
        format!(
            "native response requires {extent} bytes, exceeding its {}-byte bound",
            extent - 1
        )
    );
    assert_eq!(frames.reserved_bytes(), 0);
    assert!(pool.try_acquire_parts([48_000_000]).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_interval_http_future_keeps_original_worker_credit_until_physical_retirement() {
    let chain = chain();
    let state = Arc::clone(chain.state());
    let (admission, pool, query) = admission();
    let owner = history_producer::HistoryProducerOwner::from_admission(&admission).unwrap();
    let frames = owner.cold_frames().clone();
    let (started, entered) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let (finished, result) = tokio::sync::oneshot::channel();
    let request = tokio::spawn(run_with_stop(admission, owner, move |owner, cancelled| {
        let budget = owner.finality_budget()?;
        let prepaid = owner.allocation_context().consumed_allocated_bytes();
        started.send(()).unwrap();
        held.recv().unwrap();
        let limits = NativeFinalityProofIntervalLimits::new(
            NonZeroU64::new(1).unwrap(),
            NonZeroU64::new(4).unwrap(),
            NonZeroUsize::new(MAX_FINALITY_BLOCK_BYTES).unwrap(),
            NonZeroUsize::new(owner.response_bytes()).unwrap(),
            deadline(),
        )
        .unwrap();
        let stopped = matches!(
            state.read_finality_proof_interval(&budget, &limits, &cancelled),
            Err(FinalityProofIntervalReadError::Proof(
                NativeFinalityProofIntervalError::Cancelled
            ))
        );
        let codec_debit = owner.allocation_context().consumed_allocated_bytes() - prepaid;
        finished.send((stopped, codec_debit)).unwrap();
        Ok(())
    }));
    entered.await.unwrap();
    request.abort(); // Cancel only this test's HTTP future; the native worker is never aborted.
    let cancelled_request = request.await.unwrap_err().is_cancelled();
    let physical_held =
        pool.try_acquire_parts([48_000_000]).is_none() && query.available_permits() == 0;
    release.send(()).unwrap();
    let (stopped, codec_debit) = result.await.unwrap();
    tokio::time::timeout(crate::test_utils::HANG_LIMIT, async {
        // The query permit can retire before the worker's final allocation owner.
        // Wait for both independent resources before checking physical retirement.
        while query.available_permits() != 1 || pool.available_bytes() != 48_000_000 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(cancelled_request && physical_held);
    assert!(
        stopped,
        "cancelled original interval must stop before native acquisition"
    );
    assert_eq!(codec_debit, 0);
    assert_eq!(frames.reserved_bytes(), 0);
    assert!(pool.try_acquire_parts([48_000_000]).is_some());
}

#[tokio::test]
async fn expired_interval_route_deadline_returns_original_timeout_without_native_work() {
    let chain = chain();
    let (admission, pool, query) = admission();
    let owner = history_producer::HistoryProducerOwner::from_admission(&admission).unwrap();
    let limit = owner.response_bytes();
    let prepared = prepare(
        Arc::clone(chain.state()),
        Selection::Interval { from: 1, to: 4 },
        ResponseFormat::Norito,
        admission,
        limit,
        Instant::now(),
    )
    .await
    .unwrap();
    assert_eq!(prepared.response.status(), StatusCode::REQUEST_TIMEOUT);
    assert_eq!(prepared.bytes, 0);
    assert_eq!(owner.allocation_context().consumed_allocated_bytes(), 0);
    drop(owner);
    assert_eq!(query.available_permits(), 1);
    assert!(pool.try_acquire_parts([48_000_000]).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_and_timed_out_workers_keep_original_credit_until_unpolled_stop_control_retires() {
    struct JoinCompleted(std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>);
    impl std::task::Wake for JoinCompleted {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            if let Some(completed) = self.0.lock().unwrap().take() {
                let _ = completed.send(());
            }
        }
    }

    let chain = chain();
    for expired in [false, true] {
        let (admission, pool, query) = admission();
        let owner = history_producer::HistoryProducerOwner::from_admission(&admission).unwrap();
        // A subpool observation retains no byte-weighted query permit.
        let metadata = owner.response_metadata().clone();
        let state = Arc::clone(chain.state());
        let (started, entered) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        let (completed, notified) = tokio::sync::oneshot::channel();
        let waker = std::task::Waker::from(Arc::new(JoinCompleted(std::sync::Mutex::new(Some(
            completed,
        )))));
        let mut request = Box::pin(run_with_stop(admission, owner, move |owner, cancelled| {
            let _ = started.send(());
            let _ = held.recv();
            let height = if expired { 4 } else { 5 };
            let limits = NativeFinalityProofIntervalLimits::new(
                NonZeroU64::new(height).unwrap(),
                NonZeroU64::new(height).unwrap(),
                NonZeroUsize::new(MAX_FINALITY_BLOCK_BYTES).unwrap(),
                NonZeroUsize::new(owner.response_bytes()).unwrap(),
                if expired { Instant::now() } else { deadline() },
            )
            .unwrap();
            // Exercise the actual native missing-height or original deadline refusal.
            match state.read_finality_proof_interval(&owner.finality_budget()?, &limits, &cancelled)
            {
                Err(FinalityProofIntervalReadError::Proof(
                    NativeFinalityProofIntervalError::Deadline,
                )) => Ok(PreparedResponse::deadline(ResponseFormat::Norito)),
                Err(error) => Err(source_error(error)),
                Ok(_) => Err(Error::Query(
                    iroha_data_model::ValidationFail::InternalError(
                        "the native refusal control unexpectedly completed".to_owned(),
                    ),
                )),
            }
        }));
        let initial = {
            let mut context = std::task::Context::from_waker(&waker);
            match std::future::Future::poll(request.as_mut(), &mut context) {
                std::task::Poll::Pending => None,
                std::task::Poll::Ready(result) => Some(result),
            }
        };
        let initially_pending = initial.is_none();
        let entered = tokio::time::timeout(crate::test_utils::HANG_LIMIT, entered).await;
        let released = release.send(()).is_ok();
        // This is the sole JoinHandle's completion wake, after the physical operation
        // and the finality worker's admission/TLS owners have retired. The HTTP
        // future is deliberately not polled again until after the observations.
        let physically_closed = initially_pending
            && matches!(
                tokio::time::timeout(crate::test_utils::HANG_LIMIT, notified).await,
                Ok(Ok(()))
            );
        let control_charge = metadata.reserved_bytes();
        let original_credit_held = pool.try_acquire_parts([48_000_000]).is_none();
        let cpu_credit_retired = query.available_permits() == 1;
        // Always join/retire the original future and its result before any assertion.
        let result = match initial {
            Some(result) => result,
            None => request.await,
        };
        let precise_result = if expired {
            matches!(&result, Ok(response) if response.bytes == 0 && response.response.status() == StatusCode::REQUEST_TIMEOUT)
        } else {
            matches!(
                &result,
                Err(Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                    iroha_data_model::query::error::QueryExecutionFail::NotFound,
                )))
            )
        };
        drop(result);
        let fully_refunded =
            metadata.reserved_bytes() == 0 && pool.try_acquire_parts([48_000_000]).is_some();
        assert!(
            initially_pending && matches!(entered, Ok(Ok(()))) && released && physically_closed
        );
        assert!(
            precise_result,
            "the control must retain the exact native refusal or original 408"
        );
        assert!(
            cpu_credit_retired,
            "physical worker admission must retire at actual completion"
        );
        assert!(control_charge >= ChargedShared::<AtomicBool>::allocation_layout().size());
        assert!(
            original_credit_held,
            "native worker error must retain original query credit until the unpolled HTTP stop control retires"
        );
        assert!(
            fully_refunded,
            "observing the original result must retire all stop-control storage and query credit"
        );
    }
}

// Hold the actual State publication on its own thread until released.
fn hold_publication(
    state: Arc<CoreState>,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<()>,
) {
    let (held_tx, held_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        state.with_held_view_publication_for_reader_test(|_| {
            held_tx.send(()).unwrap();
            let _ = release_rx.recv();
        });
    });
    (held_rx, release_tx, holder)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interval_waits_out_a_busy_state_publication_that_completes_within_its_deadline() {
    let chain = chain();
    let expected = (1..=4)
        .map(|height| build_proof(&chain.state().view(), height).unwrap())
        .collect::<Vec<_>>();
    let (admission, pool, query) = admission();
    let owner = history_producer::HistoryProducerOwner::from_admission(&admission).unwrap();
    let limit = owner.response_bytes();
    drop(owner);
    let (held, release, holder) = hold_publication(Arc::clone(chain.state()));
    held.await.unwrap();
    let request = tokio::spawn(prepare(
        Arc::clone(chain.state()),
        Selection::Interval { from: 1, to: 4 },
        ResponseFormat::Norito,
        admission,
        limit,
        deadline(),
    ));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let waiting = !request.is_finished();
    release.send(()).unwrap();
    holder.join().unwrap();
    let prepared = request.await.unwrap().unwrap();
    assert!(
        waiting,
        "a held publication is waited out instead of refused"
    );
    assert_eq!(prepared.response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(prepared.response.into_body(), limit)
        .await
        .unwrap();
    assert_eq!(
        norito::decode_canonical::<Vec<SumeragiFinalityProof>>(&bytes).unwrap(),
        expected
    );
    drop(bytes);
    assert_eq!(query.available_permits(), 1);
    assert!(pool.try_acquire_parts([48_000_000]).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interval_refuses_as_busy_only_when_a_held_publication_outlasts_its_deadline() {
    let chain = chain();
    let (admission, pool, query) = admission();
    let owner = history_producer::HistoryProducerOwner::from_admission(&admission).unwrap();
    let limit = owner.response_bytes();
    let metadata = owner.response_metadata().clone();
    drop(owner);
    let (held, release, holder) = hold_publication(Arc::clone(chain.state()));
    held.await.unwrap();
    let wait = std::time::Duration::from_millis(200);
    let started = Instant::now();
    let result = prepare(
        Arc::clone(chain.state()),
        Selection::Interval { from: 1, to: 4 },
        ResponseFormat::Norito,
        admission,
        limit,
        started + wait,
    )
    .await;
    let waited = started.elapsed();
    release.send(()).unwrap();
    holder.join().unwrap();
    let Err(Error::AppServiceUnavailable { code, .. }) = result else {
        panic!("a publication held past the deadline keeps its busy refusal");
    };
    assert_eq!(code, "finality_history_busy");
    assert!(waited >= wait, "the worker waited out its whole deadline");
    assert_eq!(query.available_permits(), 1);
    assert_eq!(metadata.reserved_bytes(), 0);
    assert!(pool.try_acquire_parts([48_000_000]).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopped_interval_request_unparks_its_worker_from_a_busy_state_wait() {
    let chain = chain();
    let (admission, pool, query) = admission();
    let owner = history_producer::HistoryProducerOwner::from_admission(&admission).unwrap();
    let limit = owner.response_bytes();
    drop(owner);
    let (held, release, holder) = hold_publication(Arc::clone(chain.state()));
    held.await.unwrap();
    let request = tokio::spawn(prepare(
        Arc::clone(chain.state()),
        Selection::Interval { from: 1, to: 4 },
        ResponseFormat::Norito,
        admission,
        limit,
        deadline(),
    ));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    request.abort(); // Cancel only the HTTP future; its native worker observes the stop.
    let cancelled = request.await.is_err_and(|error| error.is_cancelled());
    // The publication is still held, so only the stop control's unpark ends the wait.
    let retired = tokio::time::timeout(crate::test_utils::HANG_LIMIT, async {
        while query.available_permits() != 1 || pool.available_bytes() != 48_000_000 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok();
    release.send(()).unwrap();
    holder.join().unwrap();
    assert!(cancelled);
    assert!(
        retired,
        "a stopped request's worker must retire while the publication is still held"
    );
}

#[inline(never)]
fn chain_of(height: u64) -> CertifiedTestChain {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000)).unwrap();
    while chain.height() < height {
        chain.commit(Vec::new());
    }
    chain
}

// One route-shaped read under its own admission, decoded from its exact Norito body.
async fn read_proofs(
    state: Arc<CoreState>,
    selection: Selection,
) -> Result<Vec<SumeragiFinalityProof>, Error> {
    let (admission, _pool, _query) = admission();
    let owner = history_producer::HistoryProducerOwner::from_admission(&admission).unwrap();
    let limit = owner.response_bytes();
    drop(owner);
    let prepared = prepare(
        state,
        selection,
        ResponseFormat::Norito,
        admission,
        limit,
        deadline(),
    )
    .await?;
    assert_eq!(prepared.response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(prepared.response.into_body(), limit)
        .await
        .unwrap();
    Ok(match selection {
        Selection::Single(_) => {
            vec![norito::decode_canonical::<SumeragiFinalityProof>(&bytes).unwrap()]
        }
        Selection::Interval { .. } => {
            norito::decode_canonical::<Vec<SumeragiFinalityProof>>(&bytes).unwrap()
        }
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_reads_wait_for_an_active_publication_and_both_succeed() {
    let chain = chain();
    let state = Arc::clone(chain.state());
    let expected = (1..=4)
        .map(|height| build_proof(&state.view(), height).unwrap())
        .collect::<Vec<_>>();
    let (held, release, publisher) = hold_publication(Arc::clone(&state));
    held.await.unwrap();
    // Both selections meet the actual publisher. Each used to answer 503
    // finality_history_busy at once; now each waits for that publication's release.
    let interval = tokio::spawn(read_proofs(
        Arc::clone(&state),
        Selection::Interval { from: 1, to: 4 },
    ));
    let single = tokio::spawn(read_proofs(Arc::clone(&state), Selection::Single(4)));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let waited = !interval.is_finished() && !single.is_finished();
    release.send(()).unwrap();
    publisher.join().unwrap();
    let interval = interval.await.unwrap();
    let single = single.await.unwrap();
    assert!(
        waited,
        "busy reads must wait for the publication's release instead of answering busy"
    );
    assert_eq!(interval.unwrap(), expected);
    assert_eq!(single.unwrap(), expected[3..]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_interval_reads_all_succeed_while_publications_repeat() {
    let chain = chain();
    let state = Arc::clone(chain.state());
    let expected = (1..=4)
        .map(|height| build_proof(&state.view(), height).unwrap())
        .collect::<Vec<_>>();
    let stop = Arc::new(AtomicBool::new(false));
    // Actual State publications keep starting and completing under both readers,
    // so their first and final captures meet active publications at random.
    let publisher = std::thread::spawn({
        let (state, stop) = (Arc::clone(&state), Arc::clone(&stop));
        move || {
            let mut publications = 0_u32;
            while !stop.load(Ordering::Acquire) {
                state.with_held_view_publication_for_reader_test(|_| {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                });
                publications += 1;
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            publications
        }
    });
    let mut results = Vec::new();
    for _ in 0..8 {
        let (whole, tail) = tokio::join!(
            read_proofs(Arc::clone(&state), Selection::Interval { from: 1, to: 4 }),
            read_proofs(Arc::clone(&state), Selection::Interval { from: 3, to: 4 }),
        );
        results.push((whole, tail));
    }
    stop.store(true, Ordering::Release);
    let publications = publisher.join().unwrap();
    assert!(publications > 0);
    for (whole, tail) in results {
        assert_eq!(whole.unwrap(), expected);
        assert_eq!(tail.unwrap(), expected[2..]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prefix_ladder_worker_climbs_from_genesis_follows_the_tip_and_stops_at_shutdown() {
    let mut chain = chain_of(10);
    let state = Arc::clone(chain.state());
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(&state);
    fixture.kura = Arc::clone(chain.kura());
    // Retained prefixes are process-local: a started node's floor is signed genesis.
    assert_eq!(state.finality_ladder_floor(10), 1);
    let shutdown = ShutdownSignal::new();
    let worker = tokio::spawn(keep_prefix_ladder_warm_in_steps(
        Arc::clone(&app),
        shutdown.clone(),
        3,
    ));
    let reaches = |height: u64, floor: u64| {
        let state = Arc::clone(&state);
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(60), async {
                while state.finality_ladder_floor(height) < floor {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .is_ok()
        }
    };
    // The startup worker finishes the last partial step through the committed tip.
    assert!(reaches(11, 10).await);
    assert_eq!(state.finality_ladder_floor(10), 7);
    // A single appended block wakes it without waiting for a whole step.
    chain.commit(Vec::new());
    assert!(reaches(12, 11).await);
    shutdown.send();
    assert_eq!(
        worker.await.unwrap(),
        ToriiCriticalWorkerExit::StoppedByShutdown
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ironwood_discovery_uses_anonymous_public_exact_certified_frames() {
    use crate::router::builder::{RouterBuilder, catalog_get};
    use iroha_torii_shared::route_catalog::{
        EnabledFeatures, RouteCatalog,
        sumeragi::{BRIDGE_FINALITY, BRIDGE_FINALITY_INTERVAL},
    };
    let _guard = crate::tests_runtime_handlers::app_auth_test_guard(
        crate::app_auth::CanonicalRequestAuthConfig::default(),
    );
    let config = TestChainConfig::new(World::new(), 10_000);
    let mut chain = CertifiedTestChain::start(config).unwrap();
    while chain.height() < 4 {
        chain.commit(Vec::new());
    }
    let expected = (2..=4)
        .map(|height| build_proof(&chain.state().view(), height).unwrap())
        .collect::<Vec<_>>();
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    fixture.chain_id = Arc::new(chain.state().view().chain_id().clone());
    fixture.signed_query_admission = Arc::new(
        routing::SignedQueryAdmission::new(
            chain.network_id(),
            Duration::from_secs(1),
            Duration::from_secs(120),
            std::num::NonZeroUsize::new(1_024).unwrap(),
        )
        .expect("authentication and proof production share the certified network"),
    );
    assert_eq!(
        fixture.signed_query_admission.network_id(),
        *fixture.state.network_id_ref()
    );
    let mut builder = RouterBuilder::new(
        app.clone(),
        RouteCatalog::new(&[BRIDGE_FINALITY, BRIDGE_FINALITY_INTERVAL]),
        EnabledFeatures::new(&[]),
    )
    .unwrap();
    builder.route(&BRIDGE_FINALITY, catalog_get(handler_bridge_finality_proof));
    builder.route(
        &BRIDGE_FINALITY_INTERVAL,
        catalog_get(handler_bridge_finality_interval),
    );
    let (router, manifest) = builder.finish().unwrap();
    let router = router
        .layer(axum::middleware::from_fn_with_state(
            manifest.route_index(),
            attach_matched_route_metadata,
        ))
        .layer(axum::middleware::from_fn(enforce_route_timeout))
        .with_state(app);
    for path in ["/v1/bridge/finality/interval/2/4", "/v1/bridge/finality/4"] {
        {
            let uri: axum::http::Uri = path.parse().unwrap();
            let mut request = axum::http::Request::builder()
                .uri(uri.clone())
                .header(axum::http::header::ACCEPT, "application/x-norito")
                .body(Body::empty())
                .unwrap();
            request
                .extensions_mut()
                .insert(crate::loopback_connect_info());
            assert!(!request.headers().contains_key("x-iroha-account"));
            let response = router.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
                .await
                .unwrap();
            if path.ends_with("2/4") {
                assert_eq!(
                    norito::decode_canonical::<Vec<SumeragiFinalityProof>>(&bytes).unwrap(),
                    expected
                );
            } else {
                assert_eq!(
                    norito::decode_canonical::<SumeragiFinalityProof>(&bytes).unwrap(),
                    expected[2]
                );
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn adjacent_publication_is_opt_in_one_height_only_and_bounded() {
    let chain = chain_of(1);
    let state = chain.state();
    let slots = tokio::sync::Semaphore::new(1);
    let mut headers = axum::http::HeaderMap::new();
    let deadline = Instant::now() + crate::test_utils::HANG_LIMIT;
    let single = Selection::Single(2);
    let started = tokio::time::Instant::now();
    wait_if_adjacent(state, single, &headers, deadline, &slots).await;
    let key = "x-iroha-finality-wait";
    headers.insert(key, "arbitrary".parse().unwrap());
    wait_if_adjacent(state, single, &headers, deadline, &slots).await;
    headers.append(key, "next".parse().unwrap());
    wait_if_adjacent(state, single, &headers, deadline, &slots).await;
    headers.insert(key, "next".parse().unwrap());
    for selection in [
        Selection::Single(1),
        Selection::Single(3),
        Selection::Interval { from: 2, to: 2 },
    ] {
        wait_if_adjacent(state, selection, &headers, deadline, &slots).await;
    }
    wait_if_adjacent(state, single, &headers, Instant::now(), &slots).await;
    assert_eq!(started.elapsed(), Duration::ZERO);
    wait_if_adjacent(state, single, &headers, deadline, &slots).await;
    assert_eq!(started.elapsed(), Duration::from_millis(400));
    assert_eq!(slots.available_permits(), 1);
}

#[tokio::test(start_paused = true)]
async fn adjacent_publication_is_cancellable_exclusive_and_wakes_on_commit() {
    let mut chain = chain_of(1);
    let state = Arc::clone(chain.state());
    let slots = tokio::sync::Semaphore::new(1);
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("x-iroha-finality-wait", "next".parse().unwrap());
    let deadline = Instant::now() + crate::test_utils::HANG_LIMIT;
    let read = || wait_if_adjacent(&state, Selection::Single(2), &headers, deadline, &slots);
    let started = tokio::time::Instant::now();
    let mut cancelled = Box::pin(read());
    tokio::select! {
        biased;
        () = &mut cancelled => panic!("an eligible read did not wait"),
        () = std::future::ready(()) => {}
    }
    assert_eq!(slots.available_permits(), 0);
    read().await;
    assert_eq!(slots.available_permits(), 0);
    drop(cancelled);
    assert_eq!(slots.available_permits(), 1);
    let mut pending = Box::pin(read());
    tokio::select! {
        biased;
        () = &mut pending => panic!("the second eligible read did not wait"),
        () = std::future::ready(()) => {}
    }
    chain.commit(Vec::new());
    pending.await;
    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(slots.available_permits(), 1);
    assert_eq!(state.committed_height(), 2);
}

async fn single_get(app: &SharedAppState, height: u64, end: Instant, opt_in: bool) -> AxResponse {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::ACCEPT,
        "application/x-norito".parse().unwrap(),
    );
    if opt_in {
        headers.insert("x-iroha-finality-wait", "next".parse().unwrap());
    }
    finite_finality_response(
        Arc::clone(app),
        Selection::Single(height),
        end,
        headers,
        ([127, 0, 0, 1], 12345).into(),
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn single_credit_queues_behind_ladder_and_keeps_original_proof_until_last_byte() {
    let chain = chain_of(2);
    let expected = build_proof(&chain.state().view(), 2).unwrap();
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    let pool = &app.query_fanout_inflight;
    assert_eq!(pool.capacity_bytes(), app.finality_working_set_bytes as u64);
    let waiters = app.app_routed_read_waiters.available_permits();
    let ladder = try_acquire_bodyless_finality_memory(&app).unwrap();
    assert!(pool.available_bytes() > 0 && pool.available_bytes() < pool.capacity_bytes());
    let mut read = Box::pin(single_get(&app, 2, deadline(), false));
    tokio::select! {
        biased;
        response = &mut read => panic!("unexpected immediate response {}", response.status()),
        () = std::future::ready(()) => {}
    }
    assert_eq!(app.app_routed_read_waiters.available_permits(), waiters - 1);
    drop(ladder);
    let response = read.await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(app.app_routed_read_waiters.available_permits(), waiters);
    let bytes = axum::body::to_bytes(response.into_body(), app.torii_proxy_max_response_bytes)
        .await
        .unwrap();
    assert_eq!(
        norito::decode_canonical::<SumeragiFinalityProof>(&bytes).unwrap(),
        expected
    );
    assert_eq!(delivered_credit(&app), kept_response_credit(bytes.len()));
    let last = bytes.slice(bytes.len() - 1..);
    drop(bytes);
    assert_eq!(
        delivered_credit(&app),
        kept_response_credit(norito::canonical_frame_len(&expected).unwrap()),
        "one retained byte keeps the backing of the whole response"
    );
    drop(last);
    assert_eq!(pool.available_bytes(), pool.capacity_bytes());
}

/// Query credit that responses in delivery hold now.
fn delivered_credit(app: &SharedAppState) -> u64 {
    app.query_fanout_inflight.capacity_bytes() - app.query_fanout_inflight.available_bytes()
}

/// Query credit of one finished native response: its exact buffer and the control corridor.
fn kept_response_credit(encoded_bytes: usize) -> u64 {
    let controls = history_producer::ProducerBudget::native_finality_metadata_bytes().unwrap();
    u64::try_from(encoded_bytes + controls).unwrap()
}

/// Every finality read used to be refused, after 30 seconds, while anything else kept credit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finality_reads_are_served_while_other_credit_stays_in_use() {
    let chain = chain_of(2);
    let expected = build_proof(&chain.state().view(), 2).unwrap();
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    let pool = &app.query_fanout_inflight;
    let ordinary = app.query_fanout_working_set_bytes as u64;
    // One byte leaves room for a native owner, the other amount only for an ordinary one.
    for in_use in [1, pool.capacity_bytes() - ordinary] {
        let unread = pool.try_acquire_parts([in_use]).unwrap();
        let response = single_get(&app, 2, deadline(), false).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), app.torii_proxy_max_response_bytes)
            .await
            .unwrap();
        assert_eq!(
            norito::decode_canonical::<SumeragiFinalityProof>(&bytes).unwrap(),
            expected
        );
        drop(bytes);
        drop(unread);
        assert_eq!(pool.available_bytes(), pool.capacity_bytes());
    }
}

/// A stranger that asks for one public proof and does not read it must not stop other reads.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unread_finality_response_returns_the_working_set_and_charges_only_its_bytes() {
    async fn read(State(app): State<SharedAppState>) -> AxResponse {
        single_get(&app, 2, deadline(), false).await
    }
    let chain = chain_of(2);
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    let pool = &app.query_fanout_inflight;
    assert_eq!(pool.capacity_bytes(), app.finality_working_set_bytes as u64);
    let router = Router::new()
        .route("/proof", axum::routing::get(read))
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            charge_query_delivery,
        ))
        .with_state(app.clone());
    let request = axum::http::Request::builder()
        .uri("/proof")
        .header(limits::REMOTE_ADDR_HEADER, "192.0.2.1")
        .body(axum::body::Body::empty())
        .unwrap();
    let unread = router.oneshot(request).await.unwrap();
    assert_eq!(unread.status(), StatusCode::OK);

    let proof = build_proof(&chain.state().view(), 2).unwrap();
    let kept = kept_response_credit(norito::canonical_frame_len(&proof).unwrap());
    assert_eq!(delivered_credit(&app), kept);
    assert_eq!(
        app.query_delivery_shares.held("192.0.2.1"),
        kept,
        "the client is charged for the credit that its response holds"
    );
    // Seven ordinary reads fit beside the unread proof; before, not even one did.
    let mut others = Vec::new();
    while let Ok(memory) = try_acquire_new_query_fanout_memory(&app) {
        others.push(memory);
    }
    let ordinary = app.query_fanout_working_set_bytes as u64;
    assert_eq!(
        others.len() as u64,
        (pool.capacity_bytes() - kept) / ordinary
    );
    assert!(!others.is_empty());
    drop(others);

    // The token in the extensions keeps the credit but admits no further read.
    let token = unread
        .extensions()
        .get::<QueryFanoutMemoryReservation>()
        .cloned()
        .unwrap();
    assert!(history_producer::HistoryProducerOwner::from_reservation(&token).is_err());
    assert!(token.admitted_envelope(&app).is_err());
    drop(token);
    drop(unread);
    assert_eq!(pool.available_bytes(), pool.capacity_bytes());
    assert_eq!(app.query_delivery_shares.held("192.0.2.1"), 0);
}

#[tokio::test(start_paused = true)]
async fn single_credit_cancellation_releases_partial_pool_credit_and_both_query_slots() {
    let chain = chain_of(1);
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    let ladder = try_acquire_bodyless_finality_memory(&app).unwrap();
    let pool = &app.query_fanout_inflight;
    let before = pool.available_bytes();
    let query = app.query_inflight.available_permits();
    let heavy = app.query_heavy_inflight.available_permits();
    let waiters = app.app_routed_read_waiters.available_permits();
    let mut read = Box::pin(single_get(&app, 1, deadline(), false));
    tokio::select! {
        biased;
        response = &mut read => panic!("unexpected immediate response {}", response.status()),
        () = std::future::ready(()) => {}
    }
    assert_eq!(app.query_inflight.available_permits(), query);
    assert_eq!(app.query_heavy_inflight.available_permits(), heavy);
    assert_eq!(app.app_routed_read_waiters.available_permits(), waiters - 1);
    drop(read);
    assert_eq!(app.query_inflight.available_permits(), query);
    assert_eq!(app.query_heavy_inflight.available_permits(), heavy);
    assert_eq!(app.app_routed_read_waiters.available_permits(), waiters);
    assert_eq!(pool.available_bytes(), before);
    drop(ladder);
    assert_eq!(pool.available_bytes(), pool.capacity_bytes());
}

#[tokio::test(start_paused = true)]
async fn single_credit_preserves_zero_queue_refusal_and_the_first_deadline() {
    for (queue_ms, route_ms, status) in [
        (0, 500, StatusCode::TOO_MANY_REQUESTS),
        (50, 500, StatusCode::TOO_MANY_REQUESTS),
        (500, 50, StatusCode::REQUEST_TIMEOUT),
    ] {
        let chain = chain_of(1);
        let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
        let fixture = Arc::get_mut(&mut app).unwrap();
        fixture.state = Arc::clone(chain.state());
        fixture.kura = Arc::clone(chain.kura());
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::from_millis(queue_ms);
        let ladder = try_acquire_bodyless_finality_memory(&app).unwrap();
        let started = tokio::time::Instant::now();
        let end = started + Duration::from_millis(route_ms);
        let response = single_get(&app, 1, end.into_std(), false).await;
        assert_eq!(response.status(), status);
        if status == StatusCode::TOO_MANY_REQUESTS {
            assert_eq!(
                response.headers()["x-iroha-reject-code"],
                "query_capacity_exceeded"
            );
        }
        let budget = Duration::from_millis(queue_ms.min(route_ms));
        assert!(started.elapsed() >= budget);
        assert!(started.elapsed() <= budget + Duration::from_millis(1));
        drop(ladder);
        assert_eq!(
            app.query_fanout_inflight.available_bytes(),
            app.query_fanout_inflight.capacity_bytes()
        );
    }
}

#[cfg(feature = "app_api")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn single_credit_one_heavy_slot_allows_both_memory_first_and_cpu_first_readers_to_drain() {
    let chain = chain_of(2);
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    fixture.query_heavy_inflight = Arc::new(tokio::sync::Semaphore::new(1));
    let pool = &app.query_fanout_inflight;
    let query = app.query_inflight.available_permits();
    let waiters = app.app_routed_read_waiters.available_permits();
    let routed = acquire_app_routed_read_http_memory(&app, app.query_fanout_working_set_bytes)
        .await
        .unwrap();
    assert!(pool.available_bytes() > 0 && pool.available_bytes() < pool.capacity_bytes());
    let mut read = Box::pin(single_get(&app, 2, deadline(), false));
    assert!(futures::poll!(read.as_mut()).is_pending());
    assert_eq!(app.app_routed_read_waiters.available_permits(), waiters - 1);

    // A previously admitted routed reader must be able to finish immediately.
    let mut routed_cpu = Box::pin(
        COLLECTION_READ_MEMORY_RESERVATION.scope(routed, acquire_query_admission(&app, true)),
    );
    let std::task::Poll::Ready(Ok(holder)) = futures::poll!(routed_cpu.as_mut()) else {
        panic!("proof waiter blocked the memory holder from the only heavy slot");
    };
    assert!(holder.fanout_memory.is_some());
    drop(routed_cpu);
    drop(holder);

    // A CPU-first reader then wins the slot before the proof waiter wakes.
    // Its own memory acquisition must still make progress without a timeout.
    let cpu = app.query_heavy_inflight.try_acquire().unwrap();
    assert!(futures::poll!(read.as_mut()).is_pending());
    assert_eq!(pool.available_bytes(), pool.capacity_bytes());
    let ladder = try_acquire_bodyless_finality_memory(&app).unwrap();
    drop(cpu);
    assert!(futures::poll!(read.as_mut()).is_pending());
    assert_eq!(app.query_heavy_inflight.available_permits(), 1);
    assert_eq!(app.query_inflight.available_permits(), query);
    assert_eq!(app.app_routed_read_waiters.available_permits(), waiters - 1);
    drop(ladder);

    let response = read.await;
    assert_eq!(response.status(), StatusCode::OK);
    let proof = build_proof(&chain.state().view(), 2).unwrap();
    assert_eq!(
        delivered_credit(&app),
        kept_response_credit(norito::canonical_frame_len(&proof).unwrap())
    );
    drop(response);
    assert_eq!(pool.available_bytes(), pool.capacity_bytes());
    assert_eq!(app.query_heavy_inflight.available_permits(), 1);
    assert_eq!(app.query_inflight.available_permits(), query);
    assert_eq!(app.app_routed_read_waiters.available_permits(), waiters);
}

#[tokio::test(start_paused = true)]
async fn single_credit_does_not_restart_the_queue_after_waiting_for_heavy_admission() {
    let chain = chain_of(1);
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    let queue = Duration::from_millis(50);
    Arc::get_mut(&mut app).unwrap().query_queue_timeout = queue;
    let ladder = try_acquire_bodyless_finality_memory(&app).unwrap();
    let slots = &app.query_heavy_inflight;
    let all = u32::try_from(slots.available_permits()).unwrap();
    let blocked = slots.try_acquire_many(all).unwrap();
    let started = tokio::time::Instant::now();
    let mut read = Box::pin(single_get(&app, 1, deadline(), false));
    assert!(futures::poll!(read.as_mut()).is_pending());
    tokio::time::advance(Duration::from_millis(20)).await;
    drop(blocked);
    assert!(futures::poll!(read.as_mut()).is_pending());
    let response = read.await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(started.elapsed() >= queue);
    assert!(started.elapsed() <= queue + Duration::from_millis(1));
    drop(ladder);
}

#[tokio::test(start_paused = true)]
async fn single_credit_saturated_waiter_queue_fails_without_sleep() {
    let chain = chain_of(1);
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    let ladder = try_acquire_bodyless_finality_memory(&app).unwrap();
    let limit = u32::try_from(app.app_routed_read_waiters.available_permits()).unwrap();
    let occupied = app.app_routed_read_waiters.try_acquire_many(limit).unwrap();
    let started = tokio::time::Instant::now();
    let response = single_get(&app, 1, deadline(), false).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        response.headers()["x-iroha-reject-code"],
        "query_capacity_exceeded"
    );
    assert_eq!(started.elapsed(), Duration::ZERO);
    drop(occupied);
    drop(ladder);
}

#[tokio::test(start_paused = true)]
async fn single_credit_notice_does_not_pin_the_shared_fanout_pool() {
    let chain = chain_of(1);
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    let pool = &app.query_fanout_inflight;
    let before = app.query_heavy_inflight.available_permits();
    let mut read = Box::pin(single_get(&app, 2, deadline(), true));
    tokio::select! {
        biased;
        response = &mut read => panic!("expected publication wait, got {}", response.status()),
        () = std::future::ready(()) => {}
    }
    assert_eq!(app.query_heavy_inflight.available_permits(), before - 1);
    assert_eq!(pool.available_bytes(), pool.capacity_bytes());
    let ladder = try_acquire_bodyless_finality_memory(&app).unwrap();
    drop(read);
    assert_eq!(app.query_heavy_inflight.available_permits(), before);
    drop(ladder);
    assert_eq!(pool.available_bytes(), pool.capacity_bytes());
}

#[cfg(feature = "app_api")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn single_credit_never_replaces_an_inherited_smaller_owner() {
    let chain = chain_of(2);
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(chain.state());
    fixture.kura = Arc::clone(chain.kura());
    let pool = &app.query_fanout_inflight;
    let inherited = try_acquire_bodyless_finality_memory(&app).unwrap();
    let before = pool.available_bytes();
    assert!(before > 0 && before < app.finality_working_set_bytes as u64);
    let response = COLLECTION_READ_MEMORY_RESERVATION
        .scope(inherited, single_get(&app, 2, deadline(), false))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(pool.available_bytes(), before);
    drop(response);
    assert_eq!(pool.available_bytes(), pool.capacity_bytes());
}

#[tokio::test(start_paused = true)]
async fn foreground_priority_is_scoped_exclusive_and_bounded() {
    let slot = ForegroundSlot::new();
    let chain = chain_of(2);
    let state = chain.state();
    let other = chain_of(2);
    let start = tokio::time::Instant::now();
    let guard = slot.register(state, 2).unwrap();
    assert!(slot.register(state, 2).is_none());
    assert!(slot.register(other.state(), 2).is_none());
    assert!(!slot.retained_after_reader(other.state(), 2).await);
    assert!(!slot.retained_after_reader(state, 3).await);
    assert_eq!(start.elapsed(), Duration::ZERO);
    assert!(!slot.retained_after_reader(state, 2).await);
    assert_eq!(start.elapsed(), Duration::from_millis(400));
    drop(guard);
    assert!(!slot.retained_after_reader(state, 2).await);
    assert_eq!(start.elapsed(), Duration::from_millis(400));
    assert!(slot.register(other.state(), 2).is_some());
}

#[tokio::test(start_paused = true)]
async fn foreground_publication_cancellation_wakes_warmer_without_retained_progress() {
    let slot = ForegroundSlot::new();
    let slots = tokio::sync::Semaphore::new(1);
    let mut chain = chain_of(1);
    let state = Arc::clone(chain.state());
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("x-iroha-finality-wait", "next".parse().unwrap());
    let mut reader = Box::pin(wait_adjacent_with(
        &state,
        Selection::Single(2),
        &headers,
        deadline(),
        &slots,
        |height| slot.register(&state, height),
    ));
    let start = tokio::time::Instant::now();
    assert!(futures::poll!(&mut reader).is_pending());
    assert_eq!(slots.available_permits(), 0);
    chain.commit(Vec::new());
    let mut warmer = Box::pin(slot.retained_after_reader(&state, 2));
    assert!(futures::poll!(&mut warmer).is_pending());
    drop(reader);
    assert_eq!(slots.available_permits(), 1);
    assert!(!warmer.await);
    assert_eq!(start.elapsed(), Duration::ZERO);
    assert!(slot.register(&state, 2).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreground_reader_retains_exact_proof_before_warmer_and_owns_egress() {
    let mut chain = chain_of(1);
    let state = Arc::clone(chain.state());
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = Arc::get_mut(&mut app).unwrap();
    fixture.state = Arc::clone(&state);
    fixture.kura = Arc::clone(chain.kura());
    let pool = &app.query_fanout_inflight;
    let slot = ForegroundSlot::new();
    let slots = tokio::sync::Semaphore::new(1);
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("x-iroha-finality-wait", "next".parse().unwrap());
    let mut reader = Box::pin(wait_adjacent_with(
        &state,
        Selection::Single(2),
        &headers,
        deadline(),
        &slots,
        |height| slot.register(&state, height),
    ));
    assert!(futures::poll!(&mut reader).is_pending());
    assert_eq!(pool.available_bytes(), pool.capacity_bytes());
    chain.commit(Vec::new());
    let mut warmer = Box::pin(slot.retained_after_reader(&state, 2));
    assert!(futures::poll!(&mut warmer).is_pending());
    assert_eq!(state.finality_ladder_floor(3), 1);
    let guard = reader.await.unwrap().unwrap();
    assert_eq!(slots.available_permits(), 1);
    let response = single_get(&app, 2, deadline(), false).await;
    drop(guard);
    assert_eq!(response.status(), StatusCode::OK);
    assert!(warmer.await);
    assert_eq!(state.finality_ladder_floor(3), 2);
    let expected = build_proof(&state.view(), 2).unwrap();
    let kept = kept_response_credit(norito::canonical_frame_len(&expected).unwrap());
    assert_eq!(delivered_credit(&app), kept);
    let bytes = axum::body::to_bytes(response.into_body(), app.torii_proxy_max_response_bytes)
        .await
        .unwrap();
    assert_eq!(
        norito::decode_canonical::<SumeragiFinalityProof>(&bytes).unwrap(),
        expected
    );
    assert_eq!(delivered_credit(&app), kept);
    drop(bytes);
    assert_eq!(pool.available_bytes(), pool.capacity_bytes());
    // A waiter registered after completion must consult retained progress too.
    assert!(slot.retained_after_reader(&state, 2).await);
}
