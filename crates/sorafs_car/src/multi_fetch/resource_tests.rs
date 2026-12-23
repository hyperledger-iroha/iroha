// Scheduler-level tests exercise quotas, deadlines, typed errors, and consuming backpressure.
fn repeated_chunk_plan(count: usize) -> (CarBuildPlan, Arc<Vec<u8>>) {
    let bytes = Arc::new(vec![0x5a; ChunkProfile::DEFAULT.min_size]);
    let mut hasher = blake3::Hasher::new();
    for _ in 0..count {
        hasher.update(&bytes);
    }
    let plan = CarBuildPlan {
        chunk_profile: ChunkProfile::DEFAULT,
        payload_digest: hasher.finalize(),
        content_length: (bytes.len() * count) as u64,
        chunks: (0..count)
            .map(|index| crate::CarChunk {
                offset: (index * bytes.len()) as u64,
                length: bytes.len() as u32,
                digest: blake3::hash(&bytes).into(),
            })
            .collect(),
        files: vec![crate::FilePlan {
            path: vec!["payload.bin".into()],
            first_chunk: 0,
            chunk_count: count,
            size: (bytes.len() * count) as u64,
        }],
    };
    (plan, bytes)
}

#[tokio::test(start_paused = true)]
async fn scheduler_respects_real_byte_and_request_windows() {
    let (plan, payload) = repeated_chunk_plan(4);
    let mut metadata = ProviderMetadata::new();
    metadata.range_capability = Some(RangeCapability {
        max_chunk_span: payload.len() as u32,
        min_granularity: 1,
        supports_sparse_offsets: true,
        requires_alignment: false,
        supports_merkle_proof: true,
    });
    metadata.stream_budget = Some(StreamBudget {
        max_in_flight: 4,
        max_bytes_per_sec: (payload.len() * 2) as u64,
        burst_bytes: None,
    });
    metadata.requests_per_minute = Some(3);
    let started = tokio::time::Instant::now();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&calls);
    let outcome = fetch_plan_parallel(
        &plan,
        [FetchProvider::new("healthy").with_metadata(metadata)],
        move |_| {
            observed
                .lock()
                .unwrap()
                .push(tokio::time::Instant::now().duration_since(started));
            let bytes = payload.as_ref().clone();
            async move { Ok::<_, TestError>(ChunkResponse::new(bytes)) }
        },
        FetchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        *calls.lock().unwrap(),
        [
            Duration::ZERO,
            Duration::ZERO,
            Duration::from_secs(1),
            Duration::from_secs(60)
        ]
    );
    assert_eq!(outcome.provider_reports[0].failures, 0);
}

#[tokio::test(start_paused = true)]
async fn score_policy_waits_for_eligible_provider_request_quota() {
    let (plan, payload) = repeated_chunk_plan(2);
    let mut metadata = ProviderMetadata::new();
    metadata.range_capability = Some(RangeCapability {
        max_chunk_span: payload.len() as u32,
        min_granularity: 1,
        supports_sparse_offsets: true,
        requires_alignment: false,
        supports_merkle_proof: true,
    });
    metadata.requests_per_minute = Some(1);
    let started = tokio::time::Instant::now();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&calls);
    let outcome = fetch_plan_parallel(
        &plan,
        [
            FetchProvider::new("alpha"),
            FetchProvider::new("beta")
                .with_max_concurrent_chunks(NonZeroUsize::new(2).unwrap())
                .with_metadata(metadata),
        ],
        move |request| {
            assert_eq!(request.provider.id().as_str(), "beta");
            observed
                .lock()
                .unwrap()
                .push(tokio::time::Instant::now().duration_since(started));
            let bytes = payload.as_ref().clone();
            async move { Ok::<_, TestError>(ChunkResponse::new(bytes)) }
        },
        FetchOptions {
            score_policy: Some(Arc::new(DenyAlphaPolicy)),
            ..FetchOptions::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        *calls.lock().unwrap(),
        [Duration::ZERO, Duration::from_secs(60)]
    );
    assert_eq!(outcome.chunk_receipts.len(), 2);
    assert_eq!(outcome.provider_reports[0].successes, 0);
    assert_eq!(outcome.provider_reports[1].successes, 2);
    assert!(
        outcome
            .provider_reports
            .iter()
            .all(|report| report.failures == 0)
    );
}

#[tokio::test(start_paused = true)]
async fn score_policy_rejection_during_quota_cooldown_returns_without_waiting() {
    struct DenyAfterSuccess;
    impl ScorePolicy for DenyAfterSuccess {
        fn score(&self, ctx: ProviderScoreContext<'_>) -> ProviderScoreDecision {
            ProviderScoreDecision {
                allow: ctx.stats.successes == 0,
                priority_delta: 0,
            }
        }
    }

    let (plan, payload) = repeated_chunk_plan(2);
    let mut metadata = ProviderMetadata::new();
    metadata.range_capability = Some(RangeCapability {
        max_chunk_span: payload.len() as u32,
        min_granularity: 1,
        supports_sparse_offsets: true,
        requires_alignment: false,
        supports_merkle_proof: true,
    });
    metadata.requests_per_minute = Some(1);
    let started = tokio::time::Instant::now();
    let error = fetch_plan_parallel(
        &plan,
        [FetchProvider::new("beta").with_metadata(metadata)],
        move |request| {
            assert_eq!(request.spec.chunk_index, 0);
            let bytes = payload.as_ref().clone();
            async move { Ok::<_, TestError>(ChunkResponse::new(bytes)) }
        },
        FetchOptions {
            score_policy: Some(Arc::new(DenyAfterSuccess)),
            session_timeout: Duration::from_secs(1),
            ..FetchOptions::default()
        },
    )
    .await
    .unwrap_err();
    let MultiSourceError::NoPolicyEligibleProviders {
        chunk_index,
        providers,
    } = error
    else {
        panic!("policy rejection during cooldown must not wait for the session deadline")
    };
    assert_eq!(chunk_index, 1);
    assert_eq!(providers, [ProviderId::new("beta")]);
    assert_eq!(tokio::time::Instant::now(), started);
}

#[test]
fn score_policy_eligibility_survives_temporary_capacity_limits() {
    let (plan, _) = repeated_chunk_plan(1);
    let spec = &plan.try_chunk_fetch_specs().unwrap()[0];
    for stream_limit in [true, false] {
        let mut beta = ProviderState::new(FetchProvider::new("beta"));
        if stream_limit {
            beta.inflight = beta.capacity();
        } else {
            beta.burst_limit = Some(u64::from(spec.length));
            beta.bytes_inflight = 1;
        }
        let states = [ProviderState::new(FetchProvider::new("alpha")), beta];
        let mut credits = [0, 0];
        assert!(matches!(
            select_weighted_provider(
                &states,
                &mut credits,
                2,
                spec,
                &[],
                true,
                Some(&DenyAlphaPolicy),
                Instant::now(),
            ),
            ProviderSelectionOutcome::Unavailable
        ));
        let result = select_weighted_provider(
            &states,
            &mut credits,
            2,
            spec,
            &[],
            true,
            Some(&DenyAllPolicy),
            Instant::now(),
        );
        let ProviderSelectionOutcome::PolicyDenied(providers) = result else {
            panic!("all-deny policy must reject every compatible live provider")
        };
        assert_eq!(providers, [0, 1]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_provider_is_asked_again_only_while_no_other_can_take_the_chunk() {
    let (plan, _) = repeated_chunk_plan(1);
    let spec = &plan.try_chunk_fetch_specs().unwrap()[0];
    let mut states = ["failed", "other"].map(|name| ProviderState::new(FetchProvider::new(name)));
    let pick = |states: &[ProviderState], retries_left| match select_weighted_provider(
        states,
        &mut [0, 0],
        2,
        spec,
        &[0],
        retries_left,
        None,
        Instant::now(),
    ) {
        ProviderSelectionOutcome::Selected(index) => Some(index),
        ProviderSelectionOutcome::Unavailable => None,
        _ => panic!("both providers are compatible"),
    };
    assert_eq!(pick(&states, true), Some(1));
    // The other provider can be busy because it is slow. A retry bridges the wait, but the
    // last attempts are kept for a provider that was not asked yet.
    states[1].inflight = states[1].capacity();
    assert_eq!(pick(&states, true), Some(0));
    assert_eq!(pick(&states, false), None);
    states[1].inflight = 0;
    states[1].rate_window.throttle(Duration::from_secs(60));
    assert_eq!(pick(&states, true), Some(0));
    assert_eq!(pick(&states, false), None);
    states[1].disabled = true;
    assert_eq!(pick(&states, false), Some(0));
}

/// What one provider does with a request, given the chunk and the number of earlier requests
/// to the same provider.
type Behaviour = fn(usize, usize) -> (Duration, Result<(), TestError>);

struct Streamed {
    result: Result<StreamFetchOutcome, MultiSourceError>,
    elapsed: Duration,
    delivered: usize,
    /// Provider and first chunk of every request, in order.
    requests: Vec<(String, usize)>,
}

/// Stream `count` equal chunks through a window of four, with one behaviour per provider.
async fn stream_from(
    count: usize,
    providers: impl IntoIterator<Item = (FetchProvider, Behaviour)>,
    options: FetchOptions,
) -> Streamed {
    let (plan, bytes) = repeated_chunk_plan(count);
    let (providers, behaviours): (Vec<_>, Vec<_>) = providers
        .into_iter()
        .map(|(provider, behaviour)| {
            let name = provider.id().as_str().to_owned();
            (provider, (name, behaviour))
        })
        .unzip();
    let behaviours = BTreeMap::from_iter(behaviours);
    let requests = Arc::new(Mutex::new(Vec::<(String, usize)>::new()));
    let observed = Arc::clone(&requests);
    let delivered = Arc::new(AtomicUsize::new(0));
    let received = Arc::clone(&delivered);
    let options = FetchOptions {
        max_buffered_bytes: bytes.len() * 4,
        ..options
    };
    let started = Instant::now();
    let result = fetch_plan_parallel_with_observer(
        &plan,
        providers,
        move |request| {
            let name = request.provider.id().as_str().to_owned();
            let chunk = request.spec.chunk_index;
            let mut requests = observed.lock().unwrap();
            let earlier = requests.iter().filter(|(asked, _)| *asked == name).count();
            let (delay, verdict) = behaviours[&name](chunk, earlier);
            requests.push((name, chunk));
            let length = request
                .car_range
                .as_ref()
                .map_or(bytes.len(), |range| range.length() as usize);
            let body = vec![bytes[0]; length];
            async move {
                tokio::time::sleep(delay).await;
                verdict.map(|()| ChunkResponse::new(body))
            }
        },
        options,
        move |chunk: ChunkDelivery<'_>| {
            assert_eq!(
                chunk.chunk_index,
                received.fetch_add(1, Ordering::SeqCst),
                "chunks must arrive once and in order"
            );
            Ok(())
        },
    )
    .await;
    let requests = requests.lock().unwrap().clone();
    Streamed {
        result,
        elapsed: started.elapsed(),
        delivered: delivered.load(Ordering::SeqCst),
        requests,
    }
}

fn single(name: &str) -> FetchProvider {
    FetchProvider::new(name).with_max_concurrent_chunks(NonZeroUsize::new(1).unwrap())
}

const FAST: Behaviour = |_, _| (Duration::from_millis(100), Ok(()));
/// Answers correctly, just inside the 30-second limit of one gateway request.
const NEARLY_TIMED_OUT: Behaviour = |_, _| (Duration::from_secs(29), Ok(()));

#[tokio::test(start_paused = true)]
async fn a_correct_but_very_slow_provider_does_not_hold_back_the_object() {
    let streamed = stream_from(
        400,
        [(single("fast"), FAST), (single("slow"), NEARLY_TIMED_OUT)],
        FetchOptions::default(),
    )
    .await;
    let outcome = streamed.result.expect("the fast provider has every chunk");
    assert_eq!(streamed.delivered, 400);
    // The fast provider alone needs 40 seconds. Without a takeover, each slow answer would
    // release only the four chunks of the window, and the object would take over 40 minutes.
    assert!(
        streamed.elapsed < Duration::from_secs(60),
        "{:?}",
        streamed.elapsed
    );
    // A takeover is no failed attempt, and the slow provider stays usable.
    assert!(outcome.chunk_receipts.iter().all(|r| r.attempts == 1));
    assert!(
        outcome
            .provider_reports
            .iter()
            .all(|report| report.failures == 0 && !report.disabled)
    );
}

#[tokio::test(start_paused = true)]
async fn a_slow_provider_still_serves_the_chunk_that_only_it_has() {
    let streamed = stream_from(
        12,
        [
            (
                single("fast"),
                (|chunk, _| {
                    let verdict = if chunk == 5 {
                        Err(TestError("chunk missing"))
                    } else {
                        Ok(())
                    };
                    (Duration::from_millis(100), verdict)
                }) as Behaviour,
            ),
            (single("slow"), NEARLY_TIMED_OUT),
        ],
        FetchOptions::default(),
    )
    .await;
    let outcome = streamed.result.expect("the slow provider has the chunk");
    assert_eq!(outcome.chunk_receipts[5].provider.as_str(), "slow");
    // At most one pause and one slow answer, which nobody else can take over.
    assert!(
        streamed.elapsed < Duration::from_secs(90),
        "{:?}",
        streamed.elapsed
    );
    // One chunk that the fast provider lacks says nothing about its other chunks.
    let fast = &outcome.provider_reports[0];
    assert_eq!((fast.failures, fast.disabled), (3, false));
}

#[tokio::test(start_paused = true)]
async fn providers_of_similar_speed_do_not_take_over_from_each_other() {
    let streamed = stream_from(
        40,
        [
            (
                single("a"),
                (|_, _| (Duration::from_secs(4), Ok(()))) as Behaviour,
            ),
            (
                single("b"),
                (|_, _| (Duration::from_secs(10), Ok(()))) as Behaviour,
            ),
        ],
        FetchOptions::default(),
    )
    .await;
    streamed.result.expect("both providers have every chunk");
    assert_eq!(streamed.requests.len(), 40, "{:?}", streamed.requests);
}

#[tokio::test(start_paused = true)]
async fn an_idle_provider_takes_over_the_only_request_of_a_small_object() {
    let streamed = stream_from(
        1,
        [(single("slow"), NEARLY_TIMED_OUT), (single("idle"), FAST)],
        FetchOptions::default(),
    )
    .await;
    let outcome = streamed.result.expect("both providers have the chunk");
    assert_eq!(outcome.chunk_receipts[0].provider.as_str(), "idle");
    // The idle provider has no known speed yet, so it waits longer than a proven one.
    assert_eq!(streamed.elapsed, Duration::from_millis(10_100));
}

#[tokio::test(start_paused = true)]
async fn one_failed_range_does_not_move_its_chunks_to_a_slow_provider() {
    let options = FetchOptions {
        coalesce_car_ranges: true,
        ..FetchOptions::default()
    };
    // The first request covers the complete window and fails, for example by a reset.
    let reset_once: Behaviour = |_, earlier| {
        let verdict = if earlier == 0 {
            Err(TestError("connection reset"))
        } else {
            Ok(())
        };
        (Duration::from_millis(100), verdict)
    };
    let streamed = stream_from(
        64,
        [
            (single("fast"), reset_once),
            (single("slow"), NEARLY_TIMED_OUT),
        ],
        options,
    )
    .await;
    streamed.result.expect("both providers have every chunk");
    assert!(
        streamed.elapsed < Duration::from_secs(10),
        "{:?}",
        streamed.elapsed
    );
}

#[tokio::test(start_paused = true)]
async fn one_lost_connection_does_not_disable_the_only_provider() {
    let four = FetchProvider::new("only").with_max_concurrent_chunks(NonZeroUsize::new(4).unwrap());
    // Four requests share the connection that breaks.
    let lost_once: Behaviour = |_, earlier| {
        let verdict = if earlier < 4 {
            Err(TestError("connection reset"))
        } else {
            Ok(())
        };
        (Duration::from_millis(100), verdict)
    };
    let streamed = stream_from(8, [(four.clone(), lost_once)], FetchOptions::default()).await;
    let outcome = streamed.result.expect("the connection works again");
    let report = &outcome.provider_reports[0];
    assert_eq!((report.failures, report.disabled), (4, false));

    // A provider that fails every new request is still disabled.
    let streamed = stream_from(
        64,
        [
            (
                four,
                (|_, _| (Duration::from_millis(100), Err(TestError("offline")))) as Behaviour,
            ),
            (single("other"), FAST),
        ],
        FetchOptions::default(),
    )
    .await;
    let outcome = streamed.result.expect("the other provider has every chunk");
    assert!(outcome.provider_reports[0].disabled);
}

#[cfg(feature = "manifest")]
#[tokio::test(start_paused = true)]
async fn a_late_quota_denial_does_not_hold_back_the_object() {
    let (plan, bytes) = repeated_chunk_plan(400);
    let chunk_len = bytes.len();
    let started = Instant::now();
    fetch_plan_parallel_with_observer(
        &plan,
        [single("fast"), single("denies")],
        move |request| {
            let bytes = bytes.as_ref().clone();
            async move {
                if request.provider.id().as_str() == "fast" {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    return Ok(ChunkResponse::new(bytes));
                }
                tokio::time::sleep(Duration::from_secs(29)).await;
                Err(crate::gateway::GatewayFetchError::RateLimited {
                    provider: "denies".into(),
                    retry_after: Duration::from_secs(1),
                })
            }
        },
        FetchOptions {
            max_buffered_bytes: chunk_len * 4,
            ..FetchOptions::default()
        },
        |_: ChunkDelivery<'_>| Ok(()),
    )
    .await
    .expect("the fast provider has every chunk");
    assert!(started.elapsed() < Duration::from_secs(60));
}

#[tokio::test(start_paused = true)]
async fn consuming_window_remains_bounded_behind_a_slow_first_chunk() {
    for count in [16, 1025] {
        let (plan, bytes) = repeated_chunk_plan(count);
        let delivered = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&delivered);
        let chunk_len = bytes.len();
        let options = FetchOptions {
            global_parallel_limit: Some(4),
            max_buffered_bytes: chunk_len * 4,
            ..FetchOptions::default()
        };
        let outcome = fetch_plan_parallel_with_observer(
            &plan,
            [FetchProvider::new("healthy")
                .with_max_concurrent_chunks(NonZeroUsize::new(4).unwrap())],
            move |request| {
                let bytes = bytes.as_ref().clone();
                async move {
                    if request.spec.chunk_index == 0 {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    Ok::<_, TestError>(ChunkResponse::new(bytes))
                }
            },
            options,
            move |chunk: ChunkDelivery<'_>| {
                assert_eq!(
                    chunk.chunk_index * chunk_len,
                    observed.fetch_add(chunk.bytes.len(), Ordering::SeqCst)
                );
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(delivered.load(Ordering::SeqCst) as u64, plan.content_length);
        assert_eq!(outcome.chunk_receipts.len(), count);
        assert_eq!(outcome.peak_buffered_bytes, chunk_len * 4);
    }
}

#[tokio::test]
async fn eager_and_spool_limits_reject_before_dispatch() {
    let (plan, _) = repeated_chunk_plan(1025);
    for options in [
        FetchOptions::default(),
        FetchOptions {
            max_payload_bytes: 1,
            ..FetchOptions::default()
        },
    ] {
        let result = fetch_plan_parallel(
            &plan,
            [FetchProvider::new("unused")],
            |_| async {
                panic!("oversized payload must be rejected before fetching");
                #[allow(unreachable_code)]
                Ok::<_, TestError>(ChunkResponse::new(Vec::new()))
            },
            options,
        )
        .await;
        assert!(matches!(result, Err(MultiSourceError::ResourceLimit(_))));
    }
}

#[tokio::test]
async fn provider_inventory_is_admitted_before_dispatch() {
    let (plan, _) = repeated_chunk_plan(1);
    let error = fetch_plan_parallel(
        &plan,
        (0..257).map(|index| FetchProvider::new(index.to_string())),
        |_| async { Err::<ChunkResponse, TestError>(TestError("unexpected dispatch")) },
        FetchOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        MultiSourceError::ResourceLimit("provider inventory exceeds 256")
    ));
}

#[cfg(feature = "manifest")]
#[tokio::test(start_paused = true)]
async fn repeated_gateway_throttle_preserves_health_and_failure_retry_budget() {
    let (plan, bytes) = repeated_chunk_plan(1);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let started = tokio::time::Instant::now();
    let outcome = fetch_plan_parallel(
        &plan,
        [FetchProvider::new("healthy"), FetchProvider::new("alpha")],
        move |request| {
            assert_eq!(request.provider.id().as_str(), "healthy");
            let call = observed.fetch_add(1, Ordering::SeqCst);
            let bytes = bytes.as_ref().clone();
            async move {
                if call < 4 {
                    Err(crate::gateway::GatewayFetchError::RateLimited {
                        provider: "healthy".into(),
                        retry_after: Duration::from_secs(2),
                    })
                } else {
                    Ok(ChunkResponse::new(bytes))
                }
            }
        },
        FetchOptions {
            per_chunk_retry_limit: Some(1),
            provider_failure_threshold: 1,
            score_policy: Some(Arc::new(DenyAlphaPolicy)),
            ..FetchOptions::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        tokio::time::Instant::now().duration_since(started),
        Duration::from_secs(8)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 5);
    assert_eq!(outcome.provider_reports[0].failures, 0);
    assert!(!outcome.provider_reports[0].disabled);
    assert_eq!(outcome.provider_reports[1].successes, 0);
    assert_eq!(outcome.provider_reports[1].failures, 0);
    assert_eq!(outcome.chunk_receipts[0].attempts, 1);
}

#[cfg(feature = "manifest")]
#[tokio::test(start_paused = true)]
async fn repeated_throttle_and_hung_transport_stop_at_session_deadline() {
    let (plan, _) = repeated_chunk_plan(1);
    let options = FetchOptions {
        session_timeout: Duration::from_secs(3),
        ..FetchOptions::default()
    };
    let error = fetch_plan_parallel(
        &plan,
        [FetchProvider::new("healthy")],
        |_| async {
            Err::<ChunkResponse, _>(crate::gateway::GatewayFetchError::RateLimited {
                provider: "healthy".into(),
                retry_after: Duration::from_secs(60),
            })
        },
        options.clone(),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, MultiSourceError::DeadlineExceeded));
    let error = fetch_plan_parallel(
        &plan,
        [FetchProvider::new("hung")],
        |_| async { std::future::pending::<Result<ChunkResponse, TestError>>().await },
        options,
    )
    .await
    .unwrap_err();
    assert!(matches!(error, MultiSourceError::DeadlineExceeded));
}

#[cfg(feature = "manifest")]
#[tokio::test]
async fn full_scheduler_preserves_governed_policy_evidence() {
    let (plan, _) = repeated_chunk_plan(1);
    let error = fetch_plan_parallel(
        &plan,
        [FetchProvider::new("policy")],
        |_| async {
            Err::<ChunkResponse, _>(crate::gateway::GatewayFetchError::PolicyBlocked {
                provider: "policy".into(),
                evidence: crate::gateway::GatewayFailureEvidence {
                    observed_status: reqwest::StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS,
                    code: "gateway_compliance_denied".into(),
                    source: "baseline".into(),
                    catalog_digest_hex: "ab".repeat(32),
                },
            })
        },
        FetchOptions {
            per_chunk_retry_limit: Some(1),
            ..FetchOptions::default()
        },
    )
    .await
    .unwrap_err();
    let MultiSourceError::ExhaustedRetries { last_error, .. } = error else {
        panic!("unexpected fetch failure")
    };
    let AttemptFailure::Provider {
        policy_block: Some(evidence),
        ..
    } = last_error.failure
    else {
        panic!("lost structured policy evidence")
    };
    assert_eq!(evidence.source, "baseline");
    assert_eq!(evidence.catalog_digest_hex, "ab".repeat(32));
}

#[test]
fn scheduler_remains_usable_on_a_plain_futures_executor() {
    let (plan, bytes) = repeated_chunk_plan(1);
    let outcome = futures::executor::block_on(fetch_plan_parallel(
        &plan,
        [FetchProvider::new("plain")],
        move |_| {
            let bytes = bytes.as_ref().clone();
            async move { Ok::<_, TestError>(ChunkResponse::new(bytes)) }
        },
        FetchOptions::default(),
    ))
    .unwrap();
    assert_eq!(outcome.chunk_receipts.len(), 1);
}

#[test]
fn plan_admission_bounds_chunks_files_and_nested_path_inventory() {
    let (mut plan, _) = repeated_chunk_plan(4);
    let options = FetchOptions {
        max_metadata_entries: 6,
        ..FetchOptions::default()
    };
    options.validate_plan_limits(&plan).unwrap();
    plan.files[0].path.insert(0, "nested".into());
    assert!(matches!(
        options.validate_plan_limits(&plan),
        Err(MultiSourceError::ResourceLimit(_))
    ));
    plan.files[0].path.remove(0);
    plan.files.push(plan.files[0].clone());
    assert!(matches!(
        options.validate_plan_limits(&plan),
        Err(MultiSourceError::ResourceLimit(_))
    ));
}

#[test]
fn concurrency_burst_does_not_override_single_request_byte_quota() {
    let (plan, bytes) = repeated_chunk_plan(1);
    let mut metadata = ProviderMetadata::new();
    metadata.range_capability = Some(RangeCapability {
        max_chunk_span: bytes.len() as u32,
        min_granularity: 1,
        supports_sparse_offsets: true,
        requires_alignment: false,
        supports_merkle_proof: true,
    });
    metadata.stream_budget = Some(StreamBudget {
        max_in_flight: 1,
        max_bytes_per_sec: bytes.len() as u64 - 1,
        burst_bytes: Some(bytes.len() as u64 * 2),
    });
    assert!(
        provider_can_serve_chunk(
            &FetchProvider::new("limited").with_metadata(metadata),
            &plan.try_chunk_fetch_specs().unwrap()[0]
        )
        .is_err()
    );
}

#[tokio::test]
async fn consuming_sink_failure_and_slow_sink_never_return_success() {
    for slow in [false, true] {
        let (plan, bytes) = repeated_chunk_plan(1);
        let result = fetch_plan_parallel_with_observer(
            &plan,
            [FetchProvider::new("healthy")],
            move |_| {
                let bytes = bytes.as_ref().clone();
                async move { Ok::<_, TestError>(ChunkResponse::new(bytes)) }
            },
            FetchOptions {
                session_timeout: if slow {
                    Duration::from_millis(100)
                } else {
                    Duration::from_secs(30)
                },
                ..FetchOptions::default()
            },
            move |_: ChunkDelivery<'_>| {
                if slow {
                    std::thread::sleep(Duration::from_millis(150));
                    Ok(())
                } else {
                    Err(ObserverError::new("disk full"))
                }
            },
        )
        .await;
        assert!(if slow {
            matches!(result, Err(MultiSourceError::DeadlineExceeded))
        } else {
            matches!(result, Err(MultiSourceError::ObserverFailed { .. }))
        });
    }
}
