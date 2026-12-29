use std::{
    collections::{BTreeSet, HashMap},
    convert::TryInto,
    fmt,
    fs::File,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    num::{NonZeroU32, NonZeroUsize},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use super::*;
use crate::{
    bindings::{config_from_json, config_to_json},
    soranet::{
        CircuitId, CircuitRetirementReason, Endpoint, GuardRecord, GuardSet, PathMetadata,
        RelayDescriptor, RelayDirectory, RelayRoles,
    },
    taikai_cache::TaikaiPullQueueConfig,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use futures::executor::block_on;
#[cfg(feature = "local-quic-proxy")]
use iroha_data_model::soranet::privacy_metrics::{
    SoranetPrivacyEventActiveSampleV1, SoranetPrivacyEventHandshakeFailureV1,
    SoranetPrivacyEventHandshakeSuccessV1, SoranetPrivacyEventThrottleV1,
    SoranetPrivacyEventVerifiedBytesV1, SoranetPrivacyThrottleScopeV1,
};
use iroha_logger::{telemetry::Channel, test_logger};
use iroha_telemetry::metrics::global_or_default;
use norito::json::{self, Map, Value};
use rand::rand_core::TryRngCore;
use reqwest::Url;
use sorafs_car::{
    CarBuildPlan, CarChunk, ChunkFetchSpec, ChunkStore, FilePlan, TaikaiSegmentHint,
    multi_fetch::{ChunkResponse, FetchProvider, FetchRequest, TransportHint},
    scoreboard::{IneligibilityReason, ProviderTelemetry},
};
use sorafs_chunker::ChunkProfile;
use sorafs_manifest::{StreamTokenBodyV1, StreamTokenV1};
use tokio::sync::Mutex as AsyncMutex;

fn relay_id(byte: u8) -> [u8; 32] {
    [byte; 32]
}

fn entry_descriptor(id_byte: u8, weight: u32, endpoints: Vec<Endpoint>) -> RelayDescriptor {
    RelayDescriptor {
        relay_id: relay_id(id_byte),
        guard_weight: weight,
        bandwidth_bytes_per_sec: 0,
        reputation_weight: 0,
        roles: RelayRoles::new(true, true, true),
        endpoints,
        pq_kem_public: None,
        certificate: None,
        path_metadata: PathMetadata::default(),
    }
}

fn provider_metadata(id: &str) -> ProviderMetadata {
    let mut metadata = ProviderMetadata::new();
    metadata.provider_id = Some(id.to_owned());
    metadata.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    metadata.capability_names = vec![
        "soranet_pq".into(),
        "soranet_pq_guard".into(),
        format!("soranet_guard_pq_{id}"),
    ];
    metadata.range_capability = Some(multi_fetch::RangeCapability {
        max_chunk_span: 2_097_152,
        min_granularity: 1024,
        supports_sparse_offsets: true,
        requires_alignment: false,
        supports_merkle_proof: true,
    });
    metadata.stream_budget = Some(multi_fetch::StreamBudget {
        max_in_flight: 4,
        max_bytes_per_sec: 4 * 1024 * 1024,
        burst_bytes: Some(4 * 1024 * 1024),
    });
    metadata
}

fn transport_hint(protocol: String, protocol_id: u8, priority: u8) -> TransportHint {
    TransportHint {
        protocol,
        protocol_id,
        priority,
    }
}

fn guard_record(
    relay_id: iroha_data_model::soranet::RelayId,
    pinned_at_unix: u64,
    endpoint: Endpoint,
    scores: (u32, u64, u32),
    pq_kem_public: Option<Vec<u8>>,
) -> GuardRecord {
    let (guard_weight, bandwidth_bytes_per_sec, reputation_weight) = scores;
    GuardRecord {
        relay_id,
        pinned_at_unix,
        endpoint,
        guard_weight,
        bandwidth_bytes_per_sec,
        reputation_weight,
        pq_kem_public,
        certificate: None,
        path_metadata: PathMetadata::default(),
    }
}

fn owned_provider_ids(providers: Vec<FetchProvider>) -> Vec<String> {
    providers
        .into_iter()
        .filter_map(|provider| provider.metadata()?.provider_id.clone())
        .collect()
}

fn provider_metadata_ids(providers: &[FetchProvider]) -> Vec<String> {
    providers
        .iter()
        .filter_map(|provider| provider.metadata()?.provider_id.clone())
        .collect()
}

fn assert_close(lhs: f64, rhs: f64) {
    let delta = (lhs - rhs).abs();
    assert!(delta < 1e-6, "expected {lhs} ≈ {rhs} (delta {delta})");
}

fn directory_descriptor(id: u8, roles: RelayRoles, pq: bool) -> RelayDescriptor {
    let mut descriptor = RelayDescriptor {
        relay_id: [id; 32],
        guard_weight: 50,
        bandwidth_bytes_per_sec: 0,
        reputation_weight: 0,
        roles,
        endpoints: vec![Endpoint::new(format!("soranet://relay-{id:02x}"), 0)],
        pq_kem_public: None,
        certificate: None,
        path_metadata: PathMetadata::default(),
    };
    if pq {
        descriptor.pq_kem_public = Some(vec![id]);
    }
    descriptor
}

fn should_skip_socket_permission(message: &str) -> bool {
    message.contains("Operation not permitted") || message.contains("Permission denied")
}

#[derive(Debug)]
struct HedgedTestError(&'static str);

impl fmt::Display for HedgedTestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for HedgedTestError {}

struct FailingJobIdRng;

#[derive(Debug)]
struct FailingJobIdRngError;

impl fmt::Display for FailingJobIdRngError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("failing SoraFS fetch job id RNG")
    }
}

impl TryRngCore for FailingJobIdRng {
    type Error = FailingJobIdRngError;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Err(FailingJobIdRngError)
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Err(FailingJobIdRngError)
    }

    fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> Result<(), Self::Error> {
        Err(FailingJobIdRngError)
    }
}

impl TryCryptoRng for FailingJobIdRng {}

#[test]
fn fetch_job_id_reports_rng_failure() {
    let mut rng = FailingJobIdRng;
    let error = generate_job_id_with_rng(&mut rng).expect_err("RNG failure should propagate");

    assert!(error.contains("failing SoraFS fetch job id RNG"));
}

fn taikai_plan_with_hint(payload: &[u8]) -> CarBuildPlan {
    let digest = blake3::hash(payload);
    let hint = TaikaiSegmentHint {
        event: "global-keynote".into(),
        stream: "stage-a".into(),
        rendition: "1080p".into(),
        sequence: 7,
        payload_len: Some(payload.len() as u64),
        payload_digest: Some(*digest.as_bytes()),
    };
    let chunk = CarChunk {
        offset: 0,
        length: payload
            .len()
            .try_into()
            .expect("small payload fits into u32"),
        digest: *digest.as_bytes(),
        taikai_segment_hint: Some(hint),
    };
    CarBuildPlan {
        chunk_profile: ChunkProfile::DEFAULT,
        payload_digest: digest,
        content_length: payload.len() as u64,
        chunks: vec![chunk],
        files: vec![FilePlan {
            path: vec!["taikai.ts".into()],
            first_chunk: 0,
            chunk_count: 1,
            size: payload.len() as u64,
        }],
    }
}

#[cfg(feature = "local-quic-proxy")]
#[tokio::test(flavor = "multi_thread")]
async fn downgrade_remediator_switches_proxy_mode() {
    test_logger();
    let proxy_cfg = LocalQuicProxyConfig {
        bind_addr: "127.0.0.1:0".into(),
        telemetry_label: Some("remediation-test".into()),
        proxy_mode: ProxyMode::Bridge,
        ..LocalQuicProxyConfig::default()
    };
    let initial_handle = match spawn_local_quic_proxy(proxy_cfg.clone()) {
        Ok(handle) => handle,
        Err(ProxyError::QuinnEndpoint(message)) if should_skip_socket_permission(&message) => {
            eprintln!("skipping downgrade remediator test (loopback unavailable): {message}");
            return;
        }
        Err(err) => panic!("spawn local proxy: {err}"),
    };
    let runtime = Arc::new(AsyncMutex::new(LocalProxyRuntime::new(
        proxy_cfg.clone(),
        Some(initial_handle),
    )));
    let metrics = Arc::new(iroha_telemetry::metrics::Metrics::default());
    let remediation_cfg = DowngradeRemediationConfig {
        enabled: true,
        threshold: NonZeroU32::new(2).expect("non-zero threshold"),
        window: Duration::from_secs(30),
        cooldown: Duration::from_millis(100),
        target_mode: ProxyMode::MetadataOnly,
        resume_mode: ProxyMode::Bridge,
        modes: vec![SoranetPrivacyModeV1::Entry],
    };
    let remediator =
        DowngradeRemediator::new(Arc::clone(&runtime), remediation_cfg, Arc::clone(&metrics));

    remediator
        .observe_handshake_downgrade(0, SoranetPrivacyModeV1::Entry)
        .await;
    {
        let guard = runtime.lock().await;
        assert_eq!(guard.mode(), ProxyMode::Bridge);
    }

    remediator
        .observe_handshake_downgrade(1, SoranetPrivacyModeV1::Entry)
        .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    {
        let guard = runtime.lock().await;
        assert_eq!(guard.mode(), ProxyMode::MetadataOnly);
    }

    tokio::time::sleep(Duration::from_millis(180)).await;
    let final_handle = {
        let guard = runtime.lock().await;
        assert_eq!(guard.mode(), ProxyMode::Bridge);
        guard.handle.clone()
    };
    if let Some(handle) = final_handle {
        handle.shutdown().await;
    }
}

#[test]
fn reconcile_circuits_returns_none_when_disabled() {
    test_logger();

    let config = OrchestratorConfig {
        circuit_manager: None,
        ..OrchestratorConfig::default()
    };
    let orchestrator = Orchestrator::new(config);

    assert!(
        orchestrator
            .reconcile_circuits()
            .expect("circuit reconciliation should not fail when disabled")
            .is_none(),
        "reconciliation should be skipped when the circuit manager is disabled"
    );
    assert!(orchestrator.active_circuits().is_empty());
    assert!(orchestrator.circuit_rotation_history().is_empty());
    assert!(
        !orchestrator.record_circuit_latency(CircuitId::from_raw(7), Duration::from_millis(5),),
        "latency recording must no-op when circuits are disabled"
    );
    assert!(
        orchestrator.teardown_circuits(SystemTime::now()).is_none(),
        "teardown should return None when circuits are disabled"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn taikai_fetch_wrapper_hedges_overdue_batches() {
    test_logger();

    let plan = taikai_plan_with_hint(&[0x01, 0x02, 0x03, 0x04]);
    let cache_config = TaikaiCacheConfig::default();
    let mut queue_config = TaikaiPullQueueConfig::tuned_for_cache(&cache_config);
    queue_config.hedge_after = Duration::from_millis(5);
    let handle = TaikaiCacheHandle::with_queue_config(cache_config, queue_config);
    let bridge =
        TaikaiQueueBridge::new(handle.clone(), &plan).expect("taikai plan activates queue bridge");
    let attempts = Arc::new(AtomicUsize::new(0));
    let fetcher = {
        let attempts = attempts.clone();
        move |_request: FetchRequest| {
            let attempts = attempts.clone();
            async move {
                let idx = attempts.fetch_add(1, AtomicOrdering::SeqCst);
                if idx == 0 {
                    sleep(Duration::from_millis(20)).await;
                    return Err(HedgedTestError("primary stalled"));
                }
                Ok(ChunkResponse::new(vec![0xAA, 0xBB, 0xCC, 0xDD]))
            }
        }
    };
    let wrapped = wrap_fetcher_with_taikai_queue(fetcher, bridge);
    let chunk = plan
        .chunks
        .first()
        .expect("taikai plan must contain one chunk")
        .clone();
    let request = FetchRequest {
        provider: Arc::new(FetchProvider::new("provider-1")),
        spec: ChunkFetchSpec {
            chunk_index: 0,
            offset: chunk.offset,
            length: chunk.length,
            digest: chunk.digest,
            taikai_segment_hint: chunk.taikai_segment_hint.clone(),
        },
        attempt: 1,
    };

    let outcome = wrapped(request).await.expect("hedged fetch succeeds");
    assert_eq!(outcome.bytes, vec![0xAA, 0xBB, 0xCC, 0xDD]);
    assert_eq!(attempts.load(AtomicOrdering::SeqCst), 2);
    let stats = handle.queue_stats();
    assert!(
        stats.hedged_batches >= 1,
        "expected hedged batch to be recorded, stats={stats:?}"
    );
}

#[test]
fn reconcile_circuits_reports_and_teardown() {
    test_logger();

    let guard = guard_record(
        [0xAA; 32],
        100,
        Endpoint::new("soranet://guard-AA", 0),
        (50, 0, 0),
        Some(vec![0x42]),
    );
    let guard_set = GuardSet::new(vec![guard.clone()]);
    let directory = RelayDirectory::new(vec![
        directory_descriptor(0x11, RelayRoles::new(false, true, false), true),
        directory_descriptor(0x22, RelayRoles::new(false, false, true), true),
    ]);

    let config = OrchestratorConfig {
        guard_set: Some(guard_set),
        relay_directory: Some(directory),
        circuit_manager: Some(CircuitManagerConfig::new(Duration::from_secs(2))),
        anonymity_policy: AnonymityPolicy::GuardPq,
        ..OrchestratorConfig::default()
    };
    let orchestrator = Orchestrator::new(config);

    let initial_report = orchestrator
        .reconcile_circuits_at(UNIX_EPOCH + Duration::from_secs(10))
        .expect("initial reconciliation must succeed")
        .expect("circuit manager should be enabled");
    assert_eq!(
        initial_report.events.len(),
        1,
        "initial reconciliation should emit a build event"
    );
    assert!(
        matches!(initial_report.events[0], CircuitEvent::Built { .. }),
        "expected a built event after initial reconciliation"
    );
    assert_eq!(initial_report.active.len(), 1);
    assert!(
        initial_report.rotation_history.is_empty(),
        "rotation history should be empty after initial build"
    );

    let active_circuit = &initial_report.active[0];
    assert!(
        orchestrator.record_circuit_latency(active_circuit.id, Duration::from_millis(47)),
        "latency sample should be recorded for active circuit"
    );

    let rotated_report = orchestrator
        .reconcile_circuits_at(UNIX_EPOCH + Duration::from_secs(13))
        .expect("rotation reconciliation must succeed")
        .expect("circuit manager should remain enabled");
    assert!(
        rotated_report
            .events
            .iter()
            .any(|event| matches!(event, CircuitEvent::Retired { .. })),
        "expected a retirement event after TTL expiration"
    );
    assert!(
        orchestrator
            .circuit_rotation_history()
            .iter()
            .any(|record| matches!(record.reason, CircuitRetirementReason::Expired)),
        "rotation history should record the expired circuit"
    );

    let teardown_records = orchestrator
        .teardown_circuits(UNIX_EPOCH + Duration::from_secs(20))
        .expect("teardown should return rotation records");
    assert!(
        !teardown_records.is_empty(),
        "teardown must produce rotation records"
    );
    assert!(
        teardown_records
            .iter()
            .any(|record| matches!(record.reason, CircuitRetirementReason::ManualTeardown)),
        "teardown should tag retired circuits with ManualTeardown"
    );
    assert!(
        orchestrator.active_circuits().is_empty(),
        "no circuits should remain active after teardown"
    );
}

fn spawn_privacy_server(
    status_line: &'static str,
    body: Option<String>,
    policy_body: Option<String>,
) -> std::io::Result<(Url, thread::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let addr = listener
        .local_addr()
        .expect("obtain mock privacy server address");
    let url = Url::parse(&format!("http://127.0.0.1:{}/privacy/events", addr.port()))
        .expect("construct mock privacy server url");
    let body_bytes = body.map(|value| value.into_bytes());
    let policy_bytes = policy_body.map(|value| value.into_bytes());
    let handle = thread::spawn(move || {
        let mut remaining_privacy = body_bytes;
        let mut remaining_policy = policy_bytes;
        let expected_requests =
            usize::from(remaining_privacy.is_some()) + usize::from(remaining_policy.is_some());
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut served_requests = 0usize;
        while served_requests < expected_requests && Instant::now() < deadline {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            served_requests = served_requests.saturating_add(1);
            let mut buffer = [0u8; 4096];
            let mut received = Vec::new();
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        received.extend_from_slice(&buffer[..count]);
                        if received.windows(4).any(|chunk| chunk == b"\r\n\r\n") {
                            break;
                        }
                    }
                    Err(error) => panic!("failed to read privacy request: {error}"),
                }
            }

            let request = String::from_utf8_lossy(&received);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/privacy/events");
            let body = if path == "/policy/proxy-toggle" {
                &mut remaining_policy
            } else {
                &mut remaining_privacy
            };
            let content_length = body.as_ref().map_or(0, Vec::len);
            let mut response = format!(
                "HTTP/1.1 {status_line}\r\nConnection: close\r\nContent-Length: {content_length}\r\n"
            );
            if content_length > 0 {
                response.push_str("Content-Type: application/x-ndjson\r\n");
            }
            response.push_str("\r\n");
            stream
                .write_all(response.as_bytes())
                .expect("write mock privacy headers");
            if let Some(bytes) = body.take() {
                stream.write_all(&bytes).expect("write mock privacy body");
            }
            stream.flush().expect("flush mock privacy response");
        }
    });
    Ok((url, handle))
}

fn spawn_single_privacy_response(
    status_line: &'static str,
    extra_headers: String,
) -> std::io::Result<(Url, thread::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let url = Url::parse(&format!(
        "http://127.0.0.1:{}/privacy/events",
        address.port()
    ))
    .expect("construct local response URL");
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept privacy request");
        let mut buffer = [0u8; 4096];
        let mut request = Vec::new();
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = stream.read(&mut buffer).expect("read privacy request");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            assert!(request.len() <= 16 * 1024, "request headers are bounded");
        }
        let response =
            format!("HTTP/1.1 {status_line}\r\nConnection: close\r\n{extra_headers}\r\n");
        stream
            .write_all(response.as_bytes())
            .expect("write privacy response");
    });
    Ok((url, handle))
}

#[test]
fn outbound_url_policy_rejects_ssrf_shapes() {
    for raw in [
        "http://privacy.example.org/events",
        "https://user:secret@privacy.example.org/events",
        "https://privacy.example.org/events?cursor=1",
        "https://privacy.example.org/events#fragment",
        "https://localhost/events",
        "https://relay.local/events",
        "https://127.0.0.1/events",
        "https://127.1/events",
        "https://2130706433/events",
        "https://0x7f000001/events",
        "https://10.1.2.3/events",
        "https://169.254.169.254/latest/meta-data",
        "https://[::1]/events",
        "https://[::ffff:127.0.0.1]/events",
        "https://[fe80::1]/events",
        "https://[fc00::1]/events",
        "https://[3fff::1]/events",
        "https://[4000::1]/events",
    ] {
        let url = Url::parse(raw).expect("URL fixture parses");
        assert!(
            validate_outbound_url(&url, OutboundNetworkPolicy::PRODUCTION).is_err(),
            "unsafe URL was accepted: {raw}"
        );
    }

    for raw in [
        "https://privacy.example.org/events",
        "https://93.184.216.34/events",
        "https://[2001:4860:4860::8888]/events",
    ] {
        let url = Url::parse(raw).expect("URL fixture parses");
        validate_outbound_url(&url, OutboundNetworkPolicy::PRODUCTION)
            .unwrap_or_else(|error| panic!("public URL {raw} was rejected: {error}"));
    }
}

#[test]
fn dns_validation_rejects_mixed_private_answers_and_rebinding() {
    let public: SocketAddr = "93.184.216.34:443".parse().expect("public address");
    let private: SocketAddr = "10.0.0.8:443".parse().expect("private address");
    assert!(
        validate_resolved_addresses(
            "privacy.example.org",
            [public, private],
            OutboundNetworkPolicy::PRODUCTION,
        )
        .is_err()
    );
    assert_eq!(
        validate_resolved_addresses(
            "privacy.example.org",
            [public, public],
            OutboundNetworkPolicy::PRODUCTION,
        )
        .expect("public address set")
        .as_slice(),
        &[public]
    );

    let excessive = (1..=HARD_MAX_DNS_ANSWERS + 1)
        .map(|suffix| SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, suffix as u8)), 443));
    assert!(matches!(
        validate_resolved_addresses(
            "privacy.example.org",
            excessive,
            OutboundNetworkPolicy::PRODUCTION,
        ),
        Err(OutboundTargetError::TooManyDnsAnswers)
    ));
}

#[test]
fn privacy_endpoint_extraction_only_accepts_bounded_https_urls() {
    let mut safe = ProviderMetadata::new();
    safe.privacy_events_url = Some("https://privacy.example.org/events".into());
    let mut unsafe_http = ProviderMetadata::new();
    unsafe_http.privacy_events_url = Some("http://93.184.216.34/events".into());
    let providers = vec![
        FetchProvider::new("safe").with_metadata(safe),
        FetchProvider::new("unsafe").with_metadata(unsafe_http),
    ];
    let endpoints = privacy_endpoints_from_providers(&providers);
    assert_eq!(endpoints.len(), 1);
    assert_eq!(endpoints[0].0, "safe");
}

#[test]
fn fetch_resource_envelope_rejects_unbounded_and_excessive_values() {
    let mut options = FetchOptions {
        global_parallel_limit: Some(DEFAULT_GLOBAL_PARALLEL_LIMIT),
        ..FetchOptions::default()
    };
    assert!(bounded_fetch_options(&options).is_ok());

    options.per_chunk_retry_limit = None;
    assert!(bounded_fetch_options(&options).is_err());
    options.per_chunk_retry_limit = Some(HARD_MAX_RETRIES_PER_CHUNK + 1);
    assert!(bounded_fetch_options(&options).is_err());
    options.per_chunk_retry_limit = Some(1);
    options.provider_failure_threshold = 0;
    assert!(bounded_fetch_options(&options).is_err());
    options.provider_failure_threshold = HARD_MAX_RETRIES_PER_CHUNK + 1;
    assert!(bounded_fetch_options(&options).is_err());
    options.provider_failure_threshold = 1;
    options.global_parallel_limit = Some(HARD_MAX_GLOBAL_PARALLEL_LIMIT + 1);
    assert!(bounded_fetch_options(&options).is_err());
}

#[test]
fn privacy_payload_rejects_excessive_records_and_line_lengths() {
    let too_many_lines = "{}\n".repeat(HARD_MAX_PRIVACY_PAYLOAD_LINES + 1);
    assert!(!privacy_payload_shape_is_bounded(&too_many_lines));

    let oversized_line = "x".repeat(HARD_MAX_PRIVACY_LINE_BYTES + 1);
    assert!(!privacy_payload_shape_is_bounded(&oversized_line));
}

#[test]
fn provider_metadata_bounds_reject_attacker_controlled_growth() {
    let mut metadata = ProviderMetadata::new();
    metadata.capability_names = (0..=HARD_MAX_PROVIDER_METADATA_ITEMS)
        .map(|index| format!("capability-{index}"))
        .collect();
    assert!(validate_provider_metadata_bounds(&metadata).is_err());

    let mut metadata = ProviderMetadata::new();
    metadata.transport_hints = (0..=HARD_MAX_PROVIDER_TRANSPORT_HINTS)
        .map(|index| transport_hint(format!("transport-{index}"), 255, 1))
        .collect();
    assert!(validate_provider_metadata_bounds(&metadata).is_err());

    let mut metadata = ProviderMetadata::new();
    metadata.provider_id = Some("provider\nforged-log-line".into());
    assert!(validate_provider_metadata_bounds(&metadata).is_err());

    let mut metadata = ProviderMetadata::new();
    metadata.privacy_events_url = Some("https://privacy.example.org/events\n".into());
    assert!(validate_provider_metadata_bounds(&metadata).is_err());
}

#[tokio::test]
async fn privacy_http_client_disables_redirects() {
    let (url, handle) = match spawn_single_privacy_response(
        "302 Found",
        "Location: http://127.0.0.1:1/private\r\nContent-Length: 0\r\n".into(),
    ) {
        Ok(server) => server,
        Err(error) if should_skip_socket_permission(&error.to_string()) => return,
        Err(error) => panic!("spawn redirect server: {error}"),
    };
    let endpoint = prepare_privacy_endpoint(
        "redirect-test".into(),
        url.clone(),
        Duration::from_secs(2),
        OutboundNetworkPolicy::LOCAL_TEST,
    )
    .await
    .expect("prepare local endpoint");
    let response = endpoint
        .client
        .get(url)
        .send()
        .await
        .expect("receive redirect response");
    assert_eq!(response.status(), StatusCode::FOUND);
    handle.join().expect("redirect server exits");
}

#[tokio::test]
async fn privacy_response_rejects_oversized_declared_length_before_body() {
    let declared = HARD_MAX_PRIVACY_RESPONSE_BYTES + 1;
    let (url, handle) = match spawn_single_privacy_response(
        "200 OK",
        format!("Content-Length: {declared}\r\nContent-Type: application/x-ndjson\r\n"),
    ) {
        Ok(server) => server,
        Err(error) if should_skip_socket_permission(&error.to_string()) => return,
        Err(error) => panic!("spawn oversized response server: {error}"),
    };
    let endpoint = prepare_privacy_endpoint(
        "oversize-test".into(),
        url.clone(),
        Duration::from_secs(2),
        OutboundNetworkPolicy::LOCAL_TEST,
    )
    .await
    .expect("prepare local endpoint");
    let response = endpoint
        .client
        .get(url)
        .send()
        .await
        .expect("receive oversized response headers");
    assert!(matches!(
        read_bounded_privacy_response(response).await,
        Err(PrivacyResponseError::ContentLength { .. })
    ));
    handle.join().expect("oversized response server exits");
}

#[test]
fn compliance_example_config_parses() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let example_path =
        manifest_dir.join("../../fixtures/documentation/sorafs_compliance_policy.json");
    let file = File::open(&example_path).expect("open compliance example");
    let value: Value = norito::json::from_reader(file).expect("decode compliance example config");
    let config = bindings::config_from_json(&value).expect("parse orchestrator compliance config");

    assert_eq!(
        config.compliance.operator_jurisdictions(),
        &["US".to_string(), "JP".to_string()]
    );
    assert!(
        config
            .compliance
            .jurisdiction_opt_outs()
            .any(|code| code == "US")
    );
    let digest_vec =
        hex::decode("C6B434E5F23ABD318F01FEDB834B34BD16B46E0CC44CD70536233A632DFA3828")
            .expect("hex digest");
    let digest: [u8; Hash::LENGTH] = digest_vec.clone().try_into().expect("digest length");
    assert!(
        config
            .compliance
            .blinded_cid_opt_outs()
            .any(|entry| entry == &digest)
    );
    assert!(
        config
            .compliance
            .audit_contacts()
            .iter()
            .any(|contact| contact.starts_with("mailto:"))
    );
    let attestations = config.compliance.attestations();
    assert_eq!(attestations.len(), 2);
    let first = &attestations[0];
    assert_eq!(first.jurisdiction(), Some("US"));
    assert_eq!(
        first.document_uri(),
        "https://gov.example.org/gar/us-attestation.pdf"
    );
    let first_digest: [u8; Hash::LENGTH] =
        hex::decode("37E8AA2E0C9BE3D64B2812747307D534642856A3F234D6F087E42A54B3A8380F")
            .expect("first attestation digest")
            .try_into()
            .expect("digest len");
    assert_eq!(first.digest(), &first_digest);
    assert_eq!(first.issued_at_ms(), 1_704_000_000_000);
    assert_eq!(first.expires_at_ms(), Some(1_706_000_000_000));
    let second = &attestations[1];
    assert_eq!(second.jurisdiction(), None);
    assert_eq!(
        second.document_uri(),
        "https://gov.example.org/gar/global-attestation.json"
    );
    let second_digest: [u8; Hash::LENGTH] =
        hex::decode("9D0E16C6F42449F57AD1BB221B35A484AF881B40B3F99588635B9A5FB1F88DA2")
            .expect("second attestation digest")
            .try_into()
            .expect("digest len");
    assert_eq!(second.digest(), &second_digest);
    assert_eq!(second.issued_at_ms(), 1_704_500_000_000);
    assert_eq!(second.expires_at_ms(), None);
}

#[test]
fn compliance_config_roundtrips_in_json() {
    let digest = Hash::new(b"roundtrip");
    let mut policy = CompliancePolicy::default();
    policy.set_operator_jurisdictions(vec!["CA".to_string()]);
    policy.set_jurisdiction_opt_outs(BTreeSet::from(["CA".to_string()]));
    policy.set_blinded_cid_opt_outs(BTreeSet::from([*digest.as_ref()]));
    policy.set_audit_contacts(vec!["https://gov.example/audit".to_string()]);
    let attestation_digest = Hash::new(b"attestation-roundtrip");
    policy.set_attestations(vec![compliance::OperatorAttestation::new(
        Some("CA".to_string()),
        "https://gov.example/audit/attestation.json",
        *attestation_digest.as_ref(),
        1_704_100_000_000,
        Some(1_706_100_000_000),
    )]);

    let config = OrchestratorConfig {
        compliance: policy.clone(),
        ..OrchestratorConfig::default()
    };

    let json = bindings::config_to_json(&config);
    let parsed = bindings::config_from_json(&json).expect("roundtrip compliance config");
    assert_eq!(parsed.compliance, policy);
    let object = json
        .as_object()
        .expect("orchestrator config serialises as JSON object");
    assert!(object.contains_key("compliance"));
}
#[test]
fn taikai_cache_config_roundtrips_in_json() {
    let cache_config = TaikaiCacheConfig {
        hot_capacity_bytes: 8 * 1024 * 1024,
        hot_retention: Duration::from_secs(45),
        warm_capacity_bytes: 32 * 1024 * 1024,
        warm_retention: Duration::from_mins(3),
        cold_capacity_bytes: 256 * 1024 * 1024,
        cold_retention: Duration::from_hours(1),
        qos: QosConfig {
            priority_rate_bps: 80 * 1024 * 1024,
            standard_rate_bps: 40 * 1024 * 1024,
            bulk_rate_bps: 12 * 1024 * 1024,
            burst_multiplier: 4,
        },
        reliability: ReliabilityTuning {
            failures_to_trip: 5,
            open_secs: 7,
        },
    };
    let config = OrchestratorConfig {
        taikai_cache: Some(cache_config.clone()),
        ..OrchestratorConfig::default()
    };

    let json = bindings::config_to_json(&config);
    let parsed = bindings::config_from_json(&json).expect("roundtrip taikai cache config");
    assert_eq!(parsed.taikai_cache, Some(cache_config));
    let object = json
        .as_object()
        .expect("orchestrator config serialises as JSON object");
    assert!(object.contains_key("taikai_cache"));
}

#[test]
fn canonical_compliance_catalog_is_valid() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let catalog_path = manifest_dir.join("../../governance/compliance/soranet_opt_outs.json");
    let file = File::open(&catalog_path).expect("open canonical compliance catalog");
    let catalog_value: Value =
        norito::json::from_reader(file).expect("decode canonical compliance catalog");

    let mut root = Map::new();
    root.insert("compliance".into(), catalog_value);
    let config = bindings::config_from_json(&Value::Object(root))
        .expect("parse canonical compliance catalog");

    assert!(config.compliance.operator_jurisdictions().is_empty());
    assert!(
        config
            .compliance
            .jurisdiction_opt_outs()
            .any(|code| code == "US")
    );
    assert!(
        config
            .compliance
            .blinded_cid_opt_outs()
            .all(|digest| digest.len() == Hash::LENGTH)
    );
    assert!(
        config
            .compliance
            .audit_contacts()
            .iter()
            .any(|contact| contact.starts_with("https://"))
    );
}

#[test]
fn orchestrator_defaults_to_guard_policy() {
    let config = OrchestratorConfig::default();
    assert_eq!(config.anonymity_policy, AnonymityPolicy::GuardPq);
}

#[test]
fn orchestrator_refreshes_circuits_when_configured() {
    let directory = RelayDirectory::new(vec![
        entry_descriptor(0x01, 120, vec![Endpoint::new("soranet://relay-1", 0)]),
        entry_descriptor(0x02, 110, vec![Endpoint::new("soranet://relay-2", 0)]),
        entry_descriptor(0x03, 100, vec![Endpoint::new("soranet://relay-3", 0)]),
    ]);
    let guard = guard_record(
        [0x01; 32],
        0,
        Endpoint::new("soranet://relay-1", 0),
        (120, 0, 0),
        None,
    );
    let guard_set = GuardSet::new(vec![guard]);
    let config = OrchestratorConfig::default()
        .with_relay_directory(directory)
        .with_guard_set(guard_set)
        .with_circuit_manager(Some(CircuitManagerConfig::new(Duration::from_mins(5))));
    let orchestrator = Orchestrator::new(config);

    orchestrator
        .refresh_circuits()
        .expect("circuit refresh succeeds");

    let manager = orchestrator
        .circuit_manager
        .as_ref()
        .expect("circuit manager")
        .lock()
        .expect("lock circuit manager");
    assert_eq!(manager.active_circuits().len(), 1);
}

#[test]
fn policy_parsers_accept_only_exact_v1_labels() {
    assert_eq!(
        TransportPolicy::parse("soranet-first"),
        Some(TransportPolicy::SoranetPreferred)
    );
    assert_eq!(
        TransportPolicy::parse("soranet-strict"),
        Some(TransportPolicy::SoranetStrict)
    );
    assert_eq!(
        TransportPolicy::parse("direct-only"),
        Some(TransportPolicy::DirectOnly)
    );
    assert_eq!(
        AnonymityPolicy::parse("anon-guard-pq"),
        Some(AnonymityPolicy::GuardPq)
    );
    assert_eq!(
        AnonymityPolicy::parse("anon-majority-pq"),
        Some(AnonymityPolicy::MajorityPq)
    );
    assert_eq!(
        AnonymityPolicy::parse("anon-strict-pq"),
        Some(AnonymityPolicy::StrictPq)
    );
    assert_eq!(RolloutPhase::parse("canary"), Some(RolloutPhase::Canary));
    assert_eq!(RolloutPhase::parse("ramp"), Some(RolloutPhase::Ramp));
    assert_eq!(RolloutPhase::parse("default"), Some(RolloutPhase::Default));
    assert_eq!(
        WriteModeHint::parse("read-only"),
        Some(WriteModeHint::ReadOnly)
    );
    assert_eq!(
        WriteModeHint::parse("upload-pq-only"),
        Some(WriteModeHint::UploadPqOnly)
    );

    for alias in [
        "soranet_first",
        "soranet_strict",
        "soranet_only",
        "soranet-only",
        "direct_only",
        "SORANET-FIRST",
        "Soranet-Strict",
        "DIRECT-ONLY",
        " soranet-first",
        "soranet-first ",
        "",
        "unknown",
    ] {
        assert_eq!(
            TransportPolicy::parse(alias),
            None,
            "accepted transport alias {alias:?}"
        );
    }
    for alias in [
        "anon_guard_pq",
        "anon_majority_pq",
        "anon_strict_pq",
        "stage_a",
        "stage-a",
        "stagea",
        "stage_b",
        "stage-b",
        "stageb",
        "stage_c",
        "stage-c",
        "stagec",
        "ANON-GUARD-PQ",
        "Anon-Majority-Pq",
        "ANON-STRICT-PQ",
        " anon-guard-pq",
        "anon-guard-pq ",
        "",
        "anon-unknown",
    ] {
        assert_eq!(
            AnonymityPolicy::parse(alias),
            None,
            "accepted anonymity alias {alias:?}"
        );
    }
    for alias in [
        "stage_a", "stage-a", "stagea", "stage_b", "stage-b", "stageb", "stage_c", "stage-c",
        "stagec", "ga", "CANARY", "Ramp", "DEFAULT", " canary", "canary ", "", "unknown",
    ] {
        assert_eq!(
            RolloutPhase::parse(alias),
            None,
            "accepted rollout alias {alias:?}"
        );
    }
    for alias in [
        "read_only",
        "upload_pq_only",
        "READ-ONLY",
        "Upload-Pq-Only",
        " read-only",
        "read-only ",
        "",
        "unknown",
    ] {
        assert_eq!(
            WriteModeHint::parse(alias),
            None,
            "accepted write-mode alias {alias:?}"
        );
    }
}

#[test]
fn config_json_policy_override_accepts_only_exact_v1_labels() {
    let canonical = norito::json!({
        "policy_override": {
            "transport_policy": "direct-only",
            "anonymity_policy": "anon-strict-pq",
        },
        "write_mode": "upload-pq-only",
    });
    let parsed = config_from_json(&canonical).expect("parse exact V1 policy labels");
    assert_eq!(
        parsed.policy_override.transport_policy,
        Some(TransportPolicy::DirectOnly)
    );
    assert_eq!(
        parsed.policy_override.anonymity_policy,
        Some(AnonymityPolicy::StrictPq)
    );
    assert_eq!(parsed.write_mode, WriteModeHint::UploadPqOnly);

    for alias in [
        "soranet_first",
        "Soranet_Strict",
        "soranet-only",
        " direct-only",
        "direct-only ",
    ] {
        let value = norito::json!({
            "policy_override": {
                "transport_policy": alias,
            },
        });
        let error = config_from_json(&value)
            .err()
            .expect("nested transport aliases must fail closed");
        assert!(
            error
                .to_string()
                .contains("policy_override.transport_policy must be one of"),
            "unexpected rejection for {alias:?}: {error}"
        );
    }
    for alias in [
        "anon_guard_pq",
        "stage-a",
        "ANON-STRICT-PQ",
        " anon-majority-pq",
        "anon-majority-pq ",
    ] {
        let value = norito::json!({
            "policy_override": {
                "anonymity_policy": alias,
            },
        });
        let error = config_from_json(&value)
            .err()
            .expect("nested anonymity aliases must fail closed");
        assert!(
            error
                .to_string()
                .contains("policy_override.anonymity_policy must be one of"),
            "unexpected rejection for {alias:?}: {error}"
        );
    }
}

#[test]
fn config_json_roundtrip_includes_path_hints_and_circuit_ttl() {
    let relay_id = [0x11; 32];
    let hints = vec![RelayPathHint {
        relay_id,
        avg_rtt_ms: Some(18),
        region: Some("eu-central".to_string()),
        asn: Some(64_600),
        validator_lane: true,
    }];
    let config = OrchestratorConfig::default()
        .with_relay_path_hints(hints.clone())
        .with_circuit_manager(Some(CircuitManagerConfig::new(Duration::from_secs(9))));

    let value = config_to_json(&config);
    let parsed = config_from_json(&value).expect("parse config json");
    assert_eq!(parsed.relay_path_hints, hints);
    let circuit = parsed.circuit_manager.expect("circuit manager");
    assert_eq!(circuit.circuit_ttl(), Duration::from_secs(9));
}

#[test]
fn config_json_rejects_validator_masque_bypass() {
    let value = norito::json!({
        "circuit_manager": {
            "enabled": true,
            "circuit_ttl_secs": 9_u64,
            "validator_masque_bypass": true
        }
    });

    let err = match config_from_json(&value) {
        Ok(_) => panic!("bypass must be rejected"),
        Err(err) => err,
    };
    assert!(
        err.to_string()
            .contains("validator_masque_bypass is not supported"),
        "unexpected error: {err}"
    );
}

#[test]
fn config_json_rejects_invalid_relay_hint_boundaries() {
    let overflow = u64::from(u32::MAX) + 1;
    for (field, invalid, expected_error) in [
        (
            "validator_lane",
            Value::from("true"),
            "validator_lane must be a boolean",
        ),
        (
            "avg_rtt_ms",
            Value::from(overflow),
            "avg_rtt_ms exceeds u32::MAX",
        ),
        ("asn", Value::from(overflow), "asn exceeds u32::MAX"),
    ] {
        let hint = Value::Object(Map::from_iter([
            ("relay_id_hex".into(), Value::from("aa".repeat(32))),
            (field.into(), invalid),
        ]));
        let value = Value::Object(Map::from_iter([(
            "relay_path_hints".into(),
            Value::Array(vec![hint]),
        )]));

        let err = match config_from_json(&value) {
            Ok(_) => panic!("invalid relay hint must be rejected"),
            Err(err) => err,
        };
        assert!(
            err.to_string().contains(expected_error),
            "unexpected error for {field}: {err}"
        );
    }
}

#[test]
fn guard_policy_reports_deficit_when_missing_pq() {
    let mut summary = PolicySummary::new(AnonymityPolicy::GuardPq, 3, 1);
    summary.update_selected_counts(3, 0);
    assert!(summary.is_brownout());
    assert_close(summary.target_ratio(), 1.0 / 3.0);
    assert_close(summary.ratio(), 0.0);
    assert_close(summary.deficit_ratio(), 1.0 / 3.0);
    assert_close(summary.candidate_ratio(), 1.0 / 3.0);
    assert_close(summary.supply_delta_ratio(), 1.0 / 3.0);
}

#[test]
fn guard_policy_zero_deficit_when_pq_present() {
    let mut summary = PolicySummary::new(AnonymityPolicy::GuardPq, 3, 2);
    summary.update_selected_counts(3, 1);
    assert!(!summary.is_brownout());
    assert_close(summary.target_ratio(), 1.0 / 3.0);
    assert_close(summary.ratio(), 1.0 / 3.0);
    assert_close(summary.deficit_ratio(), 0.0);
    assert_close(summary.candidate_ratio(), 2.0 / 3.0);
    assert_close(summary.supply_delta_ratio(), (2.0 / 3.0) - (1.0 / 3.0));
}

#[test]
fn majority_policy_deficit_reflects_gap() {
    let mut summary = PolicySummary::new(AnonymityPolicy::MajorityPq, 4, 2);
    summary.update_selected_counts(3, 1);
    assert!(summary.is_brownout());
    assert_close(summary.target_ratio(), MAJORITY_THRESHOLD);
    assert_close(summary.ratio(), 1.0 / 3.0);
    assert_close(
        summary.deficit_ratio(),
        (MAJORITY_THRESHOLD - (1.0 / 3.0)).clamp(0.0, 1.0),
    );
    assert_close(summary.candidate_ratio(), 0.5);
    assert_close(
        summary.supply_delta_ratio(),
        (0.5_f64 - (1.0_f64 / 3.0_f64)).clamp(0.0, 1.0),
    );
}

#[test]
fn no_soranet_candidates_surface_full_deficit() {
    let summary = PolicySummary::new(AnonymityPolicy::StrictPq, 0, 0);
    assert!(!summary.is_brownout());
    assert_close(summary.deficit_ratio(), 1.0);
    assert_close(summary.candidate_ratio(), 0.0);
}

#[test]
fn policy_report_preserves_effective_fallback_stage() {
    let mut summary = PolicySummary::new(AnonymityPolicy::StrictPq, 2, 0);
    summary.set_effective_policy(AnonymityPolicy::MajorityPq);
    summary.update_selected_counts(1, 0);

    let report = PolicyReport::from(summary);
    assert_eq!(report.policy, AnonymityPolicy::StrictPq);
    assert_eq!(report.effective_policy, AnonymityPolicy::MajorityPq);
    assert!(matches!(report.status, PolicyStatus::Brownout));
}

#[test]
fn write_mode_hint_enforces_strict_policy() {
    let payload = vec![0x55; 2048];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let adverts = vec![provider_metadata("alpha")];
    let telemetry = TelemetrySnapshot::default();

    let config = OrchestratorConfig {
        write_mode: WriteModeHint::UploadPqOnly,
        ..OrchestratorConfig::default()
    };
    let orchestrator = Orchestrator::new(config.clone());
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &telemetry)
        .expect("scoreboard");

    let (transport_policy, anonymity_policy) = config
        .write_mode
        .apply(config.transport_policy, config.anonymity_policy);
    let SelectionOutcome { summary, .. } = eligible_providers(
        &scoreboard,
        config.max_providers,
        transport_policy,
        anonymity_policy,
        config.guard_set.as_ref(),
        config.relay_directory.as_ref(),
        false,
    );

    assert_eq!(summary.policy, AnonymityPolicy::StrictPq);
    assert_eq!(summary.effective_policy(), AnonymityPolicy::StrictPq);
}

#[derive(Debug, Clone)]
struct HarnessError {
    message: String,
}

impl HarnessError {
    fn provider(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for HarnessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HarnessError {}

#[test]
fn build_scoreboard_persists_json() {
    let temp = tempfile::tempdir().expect("tempdir");
    let temp_root = temp.path().canonicalize().expect("canonical tempdir");
    let persist_path = temp_root.join("scoreboard.json");

    let payload = vec![0xAB; 8192];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let adverts = vec![provider_metadata("alpha")];
    let telemetry = TelemetrySnapshot::default();

    let scoreboard_cfg = ScoreboardConfig {
        persist_path: Some(persist_path.clone()),
        ..ScoreboardConfig::default()
    };
    let orchestrator = Orchestrator::new(OrchestratorConfig {
        scoreboard: scoreboard_cfg,
        ..OrchestratorConfig::default()
    });

    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &telemetry)
        .expect("scoreboard");
    assert_eq!(scoreboard.entries().len(), 1);

    let file = File::open(persist_path).expect("scoreboard file");
    let value: Value = norito::json::from_reader(file).expect("decode json");
    let entries = value
        .as_object()
        .and_then(|map| map.get("entries"))
        .and_then(Value::as_array)
        .expect("entries array");
    assert_eq!(entries.len(), 1);
    let provider_id = entries[0]
        .as_object()
        .and_then(|map| map.get("provider_id"))
        .and_then(Value::as_str)
        .expect("provider id");
    assert_eq!(provider_id, "alpha");
}

#[test]
fn fetch_uses_eligible_provider() {
    let payload = vec![0xCD; 4096];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let good = provider_metadata("primary");
    let mut bad = ProviderMetadata::new();
    bad.provider_id = Some("secondary".into());
    bad.range_capability = None;

    let adverts = vec![good, bad];
    let telemetry = TelemetrySnapshot::default();

    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &telemetry)
        .expect("scoreboard");
    assert_eq!(scoreboard.entries().len(), 2);
    assert!(
        matches!(
            scoreboard.entries()[1].eligibility,
            Eligibility::Ineligible(IneligibilityReason::Capability(_))
        ),
        "secondary provider should be marked ineligible"
    );

    let payload_arc = Arc::new(payload);
    let fetcher = {
        let payload = Arc::clone(&payload_arc);
        move |request: FetchRequest| {
            let payload = Arc::clone(&payload);
            let start = request.spec.offset as usize;
            let end = start + request.spec.length as usize;
            let bytes = payload[start..end].to_vec();
            futures::future::ready(Ok::<ChunkResponse, std::io::Error>(ChunkResponse::new(
                bytes,
            )))
        }
    };

    let session = block_on(orchestrator.fetch_with_scoreboard(&plan, &scoreboard, fetcher))
        .expect("fetch outcome");
    assert_eq!(session.outcome.chunks.len(), plan.chunks.len());
    assert!(
        session
            .outcome
            .chunk_receipts
            .iter()
            .all(|receipt| receipt.provider.as_str() == "primary")
    );
    assert_eq!(session.policy_report.status, PolicyStatus::Met);
    assert_eq!(session.policy_report.selected_soranet_total, 1);
    assert!(!session.policy_report.uses_classical());
}

#[test]
fn fetch_respects_max_providers_limit() {
    let payload = vec![0xAB; 4096];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let adverts = vec![provider_metadata("alpha"), provider_metadata("beta")];
    let telemetry = TelemetrySnapshot::default();

    let config = OrchestratorConfig {
        max_providers: NonZeroUsize::new(1),
        ..OrchestratorConfig::default()
    };
    let orchestrator = Orchestrator::new(config);
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &telemetry)
        .expect("scoreboard");

    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let payload_arc = Arc::new(payload.clone());
    let fetcher = {
        let seen = Arc::clone(&seen);
        let payload = Arc::clone(&payload_arc);
        move |request: FetchRequest| {
            let seen = Arc::clone(&seen);
            let payload = Arc::clone(&payload);
            let start = request.spec.offset as usize;
            let end = start + request.spec.length as usize;
            let bytes = payload[start..end].to_vec();
            seen.lock()
                .expect("lock")
                .push(request.provider.id().as_str().to_string());
            futures::future::ready(Ok::<ChunkResponse, std::io::Error>(ChunkResponse::new(
                bytes,
            )))
        }
    };

    let session = block_on(orchestrator.fetch_with_scoreboard(&plan, &scoreboard, fetcher))
        .expect("fetch outcome");
    let outcome = &session.outcome;
    assert_eq!(outcome.provider_reports.len(), 1);
    let used = seen.lock().expect("lock");
    assert!(
        used.iter().all(|provider| provider == "alpha"),
        "expected only the highest-ranked provider to be used, got: {:?}",
        &*used
    );
    assert_eq!(session.policy_report.status, PolicyStatus::Met);
    assert_eq!(session.policy_report.selected_soranet_total, 1);
}

#[test]
fn transport_policy_prioritises_soranet_then_direct() {
    let payload = vec![0xCD; 2048];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let mut soranet_meta = provider_metadata("soranet-alpha");
    soranet_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];

    let mut quic_meta = provider_metadata("quic-beta");
    quic_meta.transport_hints = vec![transport_hint("quic".into(), 2, 0)];

    let mut torii_meta = provider_metadata("torii-gamma");
    torii_meta.transport_hints = vec![transport_hint("torii".into(), 1, 0)];

    let mut fallback_meta = provider_metadata("fallback-delta");
    fallback_meta.transport_hints.clear();

    let adverts = vec![soranet_meta, quic_meta, torii_meta, fallback_meta];
    let telemetry = TelemetrySnapshot::default();
    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &telemetry)
        .expect("scoreboard");

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        None,
        None,
        false,
    );
    let default_order: Vec<String> = providers
        .into_iter()
        .map(|provider| provider.id().as_str().to_string())
        .collect();

    assert_eq!(
        default_order,
        vec![
            "soranet-alpha".to_string(),
            "quic-beta".to_string(),
            "torii-gamma".to_string(),
            "fallback-delta".to_string(),
        ]
    );

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::DirectOnly,
        AnonymityPolicy::GuardPq,
        None,
        None,
        false,
    );
    let direct_order: Vec<String> = providers
        .into_iter()
        .map(|provider| provider.id().as_str().to_string())
        .collect();

    assert_eq!(
        direct_order,
        vec!["quic-beta".to_string(), "torii-gamma".to_string()]
    );

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetStrict,
        AnonymityPolicy::GuardPq,
        None,
        None,
        false,
    );
    let strict_order: Vec<String> = providers
        .into_iter()
        .map(|provider| provider.id().as_str().to_string())
        .collect();

    assert_eq!(strict_order, vec!["soranet-alpha".to_string()]);
}

#[test]
fn write_mode_hint_upload_enforces_soranet_strict() {
    let (transport, anonymity) = WriteModeHint::UploadPqOnly
        .apply(TransportPolicy::SoranetPreferred, AnonymityPolicy::GuardPq);
    assert_eq!(transport, TransportPolicy::SoranetStrict);
    assert_eq!(anonymity, AnonymityPolicy::StrictPq);

    let (transport_direct, anonymity_direct) =
        WriteModeHint::UploadPqOnly.apply(TransportPolicy::DirectOnly, AnonymityPolicy::GuardPq);
    assert_eq!(transport_direct, TransportPolicy::SoranetStrict);
    assert_eq!(anonymity_direct, AnonymityPolicy::StrictPq);
}

#[test]
fn guard_set_prioritises_pinned_provider() {
    let payload = vec![0x42; 1024];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let first_id_bytes = [0x11u8; 32];
    let second_id_bytes = [0x22u8; 32];
    let first_id_hex = hex::encode(first_id_bytes);
    let second_id_hex = hex::encode(second_id_bytes);

    let mut primary_meta = provider_metadata(&first_id_hex);
    primary_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];

    let mut secondary_meta = provider_metadata(&second_id_hex);
    secondary_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];

    let adverts = vec![primary_meta, secondary_meta];
    let telemetry = TelemetrySnapshot::default();
    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &telemetry)
        .expect("scoreboard");

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        None,
        None,
        false,
    );
    let baseline = owned_provider_ids(providers);

    assert_eq!(baseline, vec![first_id_hex.clone(), second_id_hex.clone()]);

    let guard_set = GuardSet::new(vec![guard_record(
        second_id_bytes,
        0,
        Endpoint::new("soranet://relay-secondary", 0),
        (100, 0, 0),
        None,
    )]);

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        Some(&guard_set),
        None,
        false,
    );
    let prioritised = owned_provider_ids(providers);

    assert_eq!(prioritised, vec![second_id_hex, first_id_hex]);
}

#[test]
fn guard_set_applies_capability_weighting() {
    let payload = vec![0xAA; 2048];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let alpha_id_bytes = [0x31u8; 32];
    let beta_id_bytes = [0x41u8; 32];
    let alpha_id_hex = hex::encode(alpha_id_bytes);
    let beta_id_hex = hex::encode(beta_id_bytes);

    let mut alpha_meta = provider_metadata(&alpha_id_hex);
    alpha_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    let mut beta_meta = provider_metadata(&beta_id_hex);
    beta_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];

    let mut alpha_telemetry = ProviderTelemetry::new(alpha_id_hex.clone());
    alpha_telemetry.staking_weight = Some(3.0);
    let mut beta_telemetry = ProviderTelemetry::new(beta_id_hex.clone());
    beta_telemetry.staking_weight = Some(1.0);
    let telemetry =
        TelemetrySnapshot::from_records(vec![alpha_telemetry.clone(), beta_telemetry.clone()]);

    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &[alpha_meta.clone(), beta_meta.clone()], &telemetry)
        .expect("scoreboard");

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        None,
        None,
        false,
    );
    let baseline = owned_provider_ids(providers);
    assert_eq!(baseline, vec![beta_id_hex.clone(), alpha_id_hex.clone()]);

    let guard_alpha_classical = guard_record(
        alpha_id_bytes,
        0,
        Endpoint::new("soranet://alpha-classic", 0),
        (300, 6 * 1024 * 1024, 320),
        None,
    );
    let guard_beta_pq = guard_record(
        beta_id_bytes,
        0,
        Endpoint::new("soranet://beta-pq", 0),
        (200, 8 * 1024 * 1024, 280),
        Some(vec![0x01]),
    );
    let guard_set = GuardSet::new(vec![guard_alpha_classical, guard_beta_pq]);
    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        Some(&guard_set),
        None,
        false,
    );
    let pq_pref = owned_provider_ids(providers);
    assert_eq!(pq_pref, vec![beta_id_hex.clone(), alpha_id_hex.clone()]);

    let guard_alpha_pq = guard_record(
        alpha_id_bytes,
        10,
        Endpoint::new("soranet://alpha-pq", 0),
        (150, 7 * 1024 * 1024, 340),
        Some(vec![0xAA]),
    );
    let guard_beta_heavier = guard_record(
        beta_id_bytes,
        10,
        Endpoint::new("soranet://beta-heavy", 0),
        (400, 7 * 1024 * 1024, 360),
        Some(vec![0xBB]),
    );
    let guard_set = GuardSet::new(vec![guard_alpha_pq.clone(), guard_beta_heavier]);
    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        Some(&guard_set),
        None,
        false,
    );
    let weight_pref = owned_provider_ids(providers);
    assert_eq!(weight_pref, vec![beta_id_hex.clone(), alpha_id_hex.clone()]);

    let guard_beta_equal = guard_record(
        beta_id_bytes,
        20,
        Endpoint::new("soranet://beta-peer", 0),
        (
            guard_alpha_pq.guard_weight,
            guard_alpha_pq.bandwidth_bytes_per_sec,
            guard_alpha_pq.reputation_weight,
        ),
        guard_alpha_pq.pq_kem_public.clone(),
    );
    let guard_set = GuardSet::new(vec![guard_alpha_pq, guard_beta_equal]);
    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        Some(&guard_set),
        None,
        false,
    );
    let reputation_pref = owned_provider_ids(providers);
    assert_eq!(
        reputation_pref,
        vec![alpha_id_hex.clone(), beta_id_hex.clone()]
    );

    let guard_alpha_high_bw = guard_record(
        alpha_id_bytes,
        25,
        Endpoint::new("soranet://alpha-high-bw", 0),
        (250, 9 * 1024 * 1024, 310),
        Some(vec![0xAC]),
    );
    let guard_beta_low_bw = guard_record(
        beta_id_bytes,
        25,
        Endpoint::new("soranet://beta-low-bw", 0),
        (250, 5 * 1024 * 1024, 360),
        Some(vec![0xBC]),
    );
    let guard_set = GuardSet::new(vec![guard_alpha_high_bw.clone(), guard_beta_low_bw.clone()]);
    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        Some(&guard_set),
        None,
        false,
    );
    let bandwidth_pref = owned_provider_ids(providers);
    assert_eq!(
        bandwidth_pref,
        vec![alpha_id_hex.clone(), beta_id_hex.clone()]
    );

    let guard_set = GuardSet::new(vec![guard_beta_low_bw, guard_alpha_high_bw]);
    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        Some(&guard_set),
        None,
        false,
    );
    let pq_sorted = owned_provider_ids(providers);
    assert_eq!(pq_sorted, vec![alpha_id_hex, beta_id_hex]);
}

#[test]
fn guard_set_weighting_updates_provider_weights_without_directory() {
    let payload = vec![0xCD; 4096];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let alpha_bytes = [0x71u8; 32];
    let beta_bytes = [0x72u8; 32];
    let alpha_hex = hex::encode(alpha_bytes);
    let beta_hex = hex::encode(beta_bytes);

    let mut alpha_meta = provider_metadata(&alpha_hex);
    alpha_meta.capability_names = vec!["soranet_classic".into()];
    let mut beta_meta = provider_metadata(&beta_hex);
    beta_meta.capability_names = vec![
        "soranet_pq".into(),
        "soranet_pq_guard".into(),
        "soranet_pq_strict".into(),
    ];

    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let adverts = vec![alpha_meta.clone(), beta_meta.clone()];
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &TelemetrySnapshot::default())
        .expect("scoreboard");

    let guard_alpha = guard_record(
        alpha_bytes,
        0,
        Endpoint::new("soranet://alpha-classic", 0),
        (120, 4 * 1024 * 1024, 220),
        None,
    );
    let guard_beta = guard_record(
        beta_bytes,
        0,
        Endpoint::new("soranet://beta-pq", 0),
        (240, 9 * 1024 * 1024, 340),
        Some(vec![0xB1]),
    );
    let guard_set = GuardSet::new(vec![guard_alpha, guard_beta]);

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        Some(&guard_set),
        None,
        false,
    );

    let provider_ids = provider_metadata_ids(&providers);
    assert_eq!(provider_ids, vec![beta_hex.clone(), alpha_hex.clone()]);

    let beta_weight = providers[0].weight().get();
    let alpha_weight = providers[1].weight().get();
    assert!(
        beta_weight > alpha_weight,
        "expected PQ guard weighting to increase beta weight (alpha {alpha_weight}, beta {beta_weight})"
    );
}

#[test]
fn policy_override_enforces_strict_stage_selection() {
    let payload = vec![0x77; 1024];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let mut pq_meta = provider_metadata("relay-pq");
    pq_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    pq_meta.capability_names = vec![
        "soranet_pq".into(),
        "soranet_pq_guard".into(),
        "soranet_pq_strict".into(),
    ];

    let mut classical_meta = provider_metadata("relay-classic");
    classical_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    classical_meta.capability_names = vec!["soranet_classic".into()];

    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let scoreboard = orchestrator
        .build_scoreboard(
            &plan,
            &[pq_meta.clone(), classical_meta.clone()],
            &TelemetrySnapshot::default(),
        )
        .expect("scoreboard");

    let SelectionOutcome { providers, summary } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::StrictPq,
        None,
        None,
        true,
    );
    assert_eq!(providers.len(), 1);
    assert_eq!(
        providers[0]
            .metadata()
            .and_then(|meta| meta.provider_id.clone())
            .as_deref(),
        Some("relay-pq"),
    );
    assert!(matches!(summary.status, PolicyStatus::Met));
    assert_eq!(summary.policy, AnonymityPolicy::StrictPq);

    let scoreboard = orchestrator
        .build_scoreboard(&plan, &[classical_meta], &TelemetrySnapshot::default())
        .expect("scoreboard classical");
    let SelectionOutcome { providers, summary } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::StrictPq,
        None,
        None,
        true,
    );
    assert!(providers.is_empty());
    assert!(matches!(summary.status, PolicyStatus::Brownout));
}

#[test]
fn guard_directory_weights_soranet_candidates() {
    let payload = vec![0x99; 4096];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let alpha_bytes = [0x11u8; 32];
    let beta_bytes = [0x22u8; 32];
    let gamma_bytes = [0x33u8; 32];
    let delta_bytes = [0x44u8; 32];
    let epsilon_bytes = [0x55u8; 32];

    let alpha_hex = hex::encode(alpha_bytes);
    let beta_hex = hex::encode(beta_bytes);
    let gamma_hex = hex::encode(gamma_bytes);
    let delta_hex = hex::encode(delta_bytes);
    let epsilon_hex = hex::encode(epsilon_bytes);

    fn with_bandwidth(mut metadata: ProviderMetadata, bytes_per_sec: u64) -> ProviderMetadata {
        metadata.stream_budget = Some(multi_fetch::StreamBudget {
            max_in_flight: 4,
            max_bytes_per_sec: bytes_per_sec,
            burst_bytes: Some(bytes_per_sec),
        });
        metadata
    }

    let mut alpha_meta = provider_metadata(&alpha_hex);
    alpha_meta = with_bandwidth(alpha_meta, 4 * 1024 * 1024);
    let mut beta_meta = provider_metadata(&beta_hex);
    beta_meta = with_bandwidth(beta_meta, 2 * 1024 * 1024);
    let mut gamma_meta = provider_metadata(&gamma_hex);
    gamma_meta = with_bandwidth(gamma_meta, 8 * 1024 * 1024);
    let mut delta_meta = provider_metadata(&delta_hex);
    delta_meta = with_bandwidth(delta_meta, 8 * 1024 * 1024);
    let mut epsilon_meta = provider_metadata(&epsilon_hex);
    epsilon_meta = with_bandwidth(epsilon_meta, 8 * 1024 * 1024);

    let telemetry = TelemetrySnapshot::from_records(vec![
        {
            let mut record = ProviderTelemetry::new(alpha_hex.clone());
            record.staking_weight = Some(1.3);
            record
        },
        {
            let mut record = ProviderTelemetry::new(beta_hex.clone());
            record.staking_weight = Some(1.5);
            record
        },
        {
            let mut record = ProviderTelemetry::new(gamma_hex.clone());
            record.staking_weight = Some(1.4);
            record
        },
        {
            let mut record = ProviderTelemetry::new(delta_hex.clone());
            record.staking_weight = Some(1.1);
            record
        },
        {
            let mut record = ProviderTelemetry::new(epsilon_hex.clone());
            record.staking_weight = Some(1.1);
            record
        },
    ]);

    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let adverts = vec![
        alpha_meta.clone(),
        beta_meta.clone(),
        gamma_meta.clone(),
        delta_meta.clone(),
        epsilon_meta.clone(),
    ];
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &telemetry)
        .expect("scoreboard");

    let mut alpha_descriptor =
        entry_descriptor(0x11, 150, vec![Endpoint::new("soranet://relay-alpha", 0)]);
    alpha_descriptor.pq_kem_public = Some(vec![0xAA]);
    alpha_descriptor.bandwidth_bytes_per_sec = 9 * 1024 * 1024;
    alpha_descriptor.reputation_weight = 135;
    let mut beta_descriptor =
        entry_descriptor(0x22, 240, vec![Endpoint::new("soranet://relay-beta", 0)]);
    beta_descriptor.bandwidth_bytes_per_sec = 8 * 1024 * 1024;
    beta_descriptor.reputation_weight = 130;
    let mut gamma_descriptor =
        entry_descriptor(0x33, 220, vec![Endpoint::new("soranet://relay-gamma", 0)]);
    gamma_descriptor.bandwidth_bytes_per_sec = 8 * 1024 * 1024;
    gamma_descriptor.reputation_weight = 125;
    let mut delta_descriptor =
        entry_descriptor(0x44, 220, vec![Endpoint::new("soranet://relay-delta", 0)]);
    delta_descriptor.bandwidth_bytes_per_sec = 7 * 1024 * 1024;
    delta_descriptor.reputation_weight = 120;
    let mut epsilon_descriptor =
        entry_descriptor(0x55, 220, vec![Endpoint::new("soranet://relay-epsilon", 0)]);
    epsilon_descriptor.bandwidth_bytes_per_sec = 7 * 1024 * 1024;
    epsilon_descriptor.reputation_weight = 120;

    let directory = RelayDirectory::new(vec![
        alpha_descriptor,
        beta_descriptor,
        gamma_descriptor,
        delta_descriptor,
        epsilon_descriptor,
    ]);

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        None,
        Some(&directory),
        false,
    );

    let ordered_ids = owned_provider_ids(providers);

    assert_eq!(
        ordered_ids,
        vec![delta_hex, epsilon_hex, gamma_hex, beta_hex, alpha_hex]
    );
}

#[test]
fn capability_weighting_adjusts_provider_weights() {
    let payload = vec![0xAB; 1024];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let alpha_bytes = [0x66u8; 32];
    let beta_bytes = [0x77u8; 32];
    let alpha_hex = hex::encode(alpha_bytes);
    let beta_hex = hex::encode(beta_bytes);

    let alpha_meta = provider_metadata(&alpha_hex);
    let beta_meta = provider_metadata(&beta_hex);

    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let adverts = vec![alpha_meta.clone(), beta_meta.clone()];
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &TelemetrySnapshot::default())
        .expect("scoreboard");

    let base_weights: HashMap<String, u32> = scoreboard
        .entries()
        .iter()
        .filter_map(|entry| {
            let id = entry
                .provider
                .metadata()
                .and_then(|meta| meta.provider_id.clone())?;
            Some((id, entry.provider.weight().get()))
        })
        .collect();

    let alpha_base = base_weights
        .get(&alpha_hex)
        .copied()
        .expect("expected alpha base weight");
    let beta_base = base_weights
        .get(&beta_hex)
        .copied()
        .expect("expected beta base weight");
    assert_eq!(alpha_base, beta_base);

    let mut alpha_descriptor =
        entry_descriptor(0x66, 420, vec![Endpoint::new("soranet://relay-alpha", 0)]);
    alpha_descriptor.pq_kem_public = Some(vec![0xAA]);
    alpha_descriptor.bandwidth_bytes_per_sec = 12 * 1024 * 1024;
    alpha_descriptor.reputation_weight = 185;

    let mut beta_descriptor =
        entry_descriptor(0x77, 240, vec![Endpoint::new("soranet://relay-beta", 0)]);
    beta_descriptor.bandwidth_bytes_per_sec = 4 * 1024 * 1024;
    beta_descriptor.reputation_weight = 120;

    let directory = RelayDirectory::new(vec![alpha_descriptor, beta_descriptor]);

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        None,
        Some(&directory),
        false,
    );

    let provider_ids = provider_metadata_ids(&providers);
    assert_eq!(provider_ids, vec![beta_hex.clone(), alpha_hex.clone()]);
}

#[test]
fn capability_weighting_is_deterministic_for_equal_descriptors() {
    let payload = vec![0xBC; 2048];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let first_bytes = [0x21u8; 32];
    let second_bytes = [0x11u8; 32];
    let first_hex = hex::encode(first_bytes);
    let second_hex = hex::encode(second_bytes);

    let first_meta = provider_metadata(&first_hex);
    let second_meta = provider_metadata(&second_hex);

    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let adverts = vec![first_meta.clone(), second_meta.clone()];
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &TelemetrySnapshot::default())
        .expect("scoreboard");

    let mut first_descriptor =
        entry_descriptor(0x21, 300, vec![Endpoint::new("soranet://relay-first", 0)]);
    first_descriptor.pq_kem_public = Some(vec![0x01]);
    first_descriptor.bandwidth_bytes_per_sec = 6 * 1024 * 1024;
    first_descriptor.reputation_weight = 140;

    let mut second_descriptor =
        entry_descriptor(0x11, 300, vec![Endpoint::new("soranet://relay-second", 0)]);
    second_descriptor.pq_kem_public = Some(vec![0x02]);
    second_descriptor.bandwidth_bytes_per_sec = 6 * 1024 * 1024;
    second_descriptor.reputation_weight = 140;

    let directory = RelayDirectory::new(vec![first_descriptor, second_descriptor]);

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        None,
        Some(&directory),
        false,
    );

    let ordered_ids = provider_metadata_ids(&providers);
    assert_eq!(ordered_ids, vec![second_hex.clone(), first_hex.clone()]);

    let first_weight = providers[0].weight().get();
    let second_weight = providers[1].weight().get();
    assert_eq!(
        first_weight, second_weight,
        "weights should remain equal when descriptors match (first {first_weight}, second {second_weight})"
    );
}

#[test]
fn capability_weighting_prefers_pq_descriptor_with_lower_guard_weight() {
    let payload = vec![0xCD; 1536];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let pq_bytes = [0x91u8; 32];
    let classical_bytes = [0x92u8; 32];
    let pq_hex = hex::encode(pq_bytes);
    let classical_hex = hex::encode(classical_bytes);

    let mut pq_meta = provider_metadata(&pq_hex);
    pq_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    pq_meta.capability_names = vec!["soranet_pq_guard".into()];

    let mut classical_meta = provider_metadata(&classical_hex);
    classical_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    classical_meta.capability_names = vec!["soranet_classical".into()];

    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let adverts = vec![pq_meta.clone(), classical_meta.clone()];
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &TelemetrySnapshot::default())
        .expect("scoreboard");

    let mut pq_descriptor =
        entry_descriptor(0x91, 140, vec![Endpoint::new("soranet://pq-relay", 0)]);
    pq_descriptor.pq_kem_public = Some(vec![0xAA]);
    pq_descriptor.bandwidth_bytes_per_sec = 6 * 1024 * 1024;
    pq_descriptor.reputation_weight = 115;

    let mut classical_descriptor = entry_descriptor(
        0x92,
        260,
        vec![Endpoint::new("soranet://classical-relay", 0)],
    );
    classical_descriptor.bandwidth_bytes_per_sec = 9 * 1024 * 1024;
    classical_descriptor.reputation_weight = 180;

    let directory = RelayDirectory::new(vec![pq_descriptor, classical_descriptor]);

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        None,
        Some(&directory),
        false,
    );

    let provider_ids = provider_metadata_ids(&providers);

    assert_eq!(provider_ids, vec![pq_hex, classical_hex]);
}

#[test]
fn capability_weighting_uses_descriptor_when_guard_record_is_weaker() {
    let payload = vec![0xCE; 1024];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let alpha_bytes = [0xA1u8; 32];
    let beta_bytes = [0xB2u8; 32];
    let alpha_hex = hex::encode(alpha_bytes);
    let beta_hex = hex::encode(beta_bytes);

    let mut alpha_meta = provider_metadata(&alpha_hex);
    alpha_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    alpha_meta.capability_names = vec!["soranet_pq_guard".into()];

    let mut beta_meta = provider_metadata(&beta_hex);
    beta_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    beta_meta.capability_names = vec!["soranet_pq_guard".into()];

    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let adverts = vec![alpha_meta.clone(), beta_meta.clone()];
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &TelemetrySnapshot::default())
        .expect("scoreboard");

    let alpha_record = guard_record(
        alpha_bytes,
        0,
        Endpoint::new("soranet://alpha", 0),
        (260, 5 * 1024 * 1024, 210),
        None,
    );
    let beta_record = guard_record(
        beta_bytes,
        0,
        Endpoint::new("soranet://beta", 0),
        (35, 2 * 1024 * 1024, 90),
        None,
    );
    let guard_set = GuardSet::new(vec![alpha_record, beta_record]);

    let mut alpha_descriptor =
        entry_descriptor(0xA1, 240, vec![Endpoint::new("soranet://relay-alpha", 0)]);
    alpha_descriptor.bandwidth_bytes_per_sec = 4 * 1024 * 1024;
    alpha_descriptor.reputation_weight = 180;

    let mut beta_descriptor =
        entry_descriptor(0xB2, 480, vec![Endpoint::new("soranet://relay-beta", 0)]);
    beta_descriptor.pq_kem_public = Some(vec![0x02]);
    beta_descriptor.bandwidth_bytes_per_sec = 9 * 1024 * 1024;
    beta_descriptor.reputation_weight = 260;

    let directory = RelayDirectory::new(vec![alpha_descriptor, beta_descriptor]);

    let SelectionOutcome { providers, .. } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        Some(&guard_set),
        Some(&directory),
        false,
    );

    let ordered_ids = provider_metadata_ids(&providers);
    assert_eq!(ordered_ids, vec![alpha_hex.clone(), beta_hex.clone()]);

    let alpha_weight = providers[0].weight().get();
    let beta_weight = providers[1].weight().get();
    assert!(
        beta_weight > alpha_weight,
        "descriptor weighting should boost descriptor-provided guard metrics (alpha {alpha_weight}, beta {beta_weight})"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_only_policy_rejects_soranet_only_providers() {
    test_logger();

    let payload = vec![0xEF; 2048];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let mut soranet_only = provider_metadata("relay-soranet");
    soranet_only.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];

    let orchestrator = Orchestrator::new(OrchestratorConfig {
        transport_policy: TransportPolicy::DirectOnly,
        ..OrchestratorConfig::default()
    });

    let scoreboard = orchestrator
        .build_scoreboard(&plan, &[soranet_only], &TelemetrySnapshot::default())
        .expect("scoreboard");

    let entry = scoreboard
        .entries()
        .first()
        .expect("scoreboard entry must exist");
    assert!(
        matches!(entry.eligibility, Eligibility::Eligible),
        "transport filtering runs after eligibility evaluation"
    );

    let fetcher =
        |_request: FetchRequest| -> futures::future::Ready<Result<ChunkResponse, std::io::Error>> {
            panic!("fetcher must not be called when no providers remain after filtering")
        };

    let error = orchestrator
        .fetch_with_scoreboard(&plan, &scoreboard, fetcher)
        .await
        .expect_err("direct-only policy must reject SoraNet-only providers");

    match error {
        OrchestratorError::MultiSource(multi_fetch::MultiSourceError::NoProviders) => {}
        other => panic!("expected NoProviders error, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_only_policy_prefers_direct_transports_when_available() {
    test_logger();

    let payload = sample_payload(4096);
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let soranet_meta = provider_metadata("relay-soranet");

    let mut direct_meta = provider_metadata("relay-torii");
    direct_meta.transport_hints = vec![transport_hint("torii_http_range".into(), 1, 0)];
    direct_meta.capability_names = vec!["torii_http_range".into()];

    let orchestrator = Orchestrator::new(OrchestratorConfig {
        transport_policy: TransportPolicy::DirectOnly,
        ..OrchestratorConfig::default()
    });

    let scoreboard = orchestrator
        .build_scoreboard(
            &plan,
            &[soranet_meta, direct_meta],
            &TelemetrySnapshot::default(),
        )
        .expect("scoreboard");

    let observed_providers: Arc<AsyncMutex<Vec<String>>> = Arc::new(AsyncMutex::new(Vec::new()));
    let observed_handle = Arc::clone(&observed_providers);
    let payload = Arc::new(payload);

    let fetcher = move |request: FetchRequest| {
        let payload = Arc::clone(&payload);
        let observed_handle = Arc::clone(&observed_handle);
        async move {
            observed_handle
                .lock()
                .await
                .push(request.provider.id().to_string());
            let start = request.spec.offset as usize;
            let end = start + request.spec.length as usize;
            Ok::<ChunkResponse, std::io::Error>(ChunkResponse::new(payload[start..end].to_vec()))
        }
    };

    orchestrator
        .fetch_with_scoreboard(&plan, &scoreboard, fetcher)
        .await
        .expect("direct transports should satisfy fetch requests");

    let observed = observed_providers.lock().await;
    assert!(
        !observed.is_empty(),
        "direct-only policy should use available direct transports"
    );
    assert!(
        observed.iter().all(|id| id == "relay-torii"),
        "direct-only policy must filter out SoraNet relays; saw {observed:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_mode_rejects_classical_only_guards() {
    let payload = vec![0xC1; 1024];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let mut classical_meta = provider_metadata("relay-classic");
    classical_meta.capability_names = vec!["soranet_classic".into()];

    let orchestrator = Orchestrator::new(OrchestratorConfig {
        write_mode: WriteModeHint::UploadPqOnly,
        ..OrchestratorConfig::default()
    });

    let scoreboard = orchestrator
        .build_scoreboard(&plan, &[classical_meta], &TelemetrySnapshot::default())
        .expect("scoreboard");

    let fetcher =
        |_request: FetchRequest| -> futures::future::Ready<Result<ChunkResponse, std::io::Error>> {
            panic!("fetcher must not be invoked when upload mode rejects providers")
        };

    let error = orchestrator
        .fetch_with_scoreboard(&plan, &scoreboard, fetcher)
        .await
        .expect_err("upload mode must reject classical-only providers");

    match error {
        OrchestratorError::MultiSource(multi_fetch::MultiSourceError::NoProviders) => {}
        other => panic!("expected NoProviders error, got {other:?}"),
    }
}

#[test]
fn anonymity_policy_guard_requires_pq_presence() {
    let payload = vec![0xAA; 2048];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let mut pq_meta = provider_metadata("relay-pq");
    pq_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    pq_meta.capability_names = vec!["soranet_pq".into(), "soranet_pq_guard".into()];

    let mut classical_meta = provider_metadata("relay-classic");
    classical_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    classical_meta.capability_names = vec!["soranet_classic".into()];

    let adverts = vec![pq_meta, classical_meta];
    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &TelemetrySnapshot::default())
        .expect("scoreboard");

    let SelectionOutcome { providers, summary } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::GuardPq,
        None,
        None,
        false,
    );

    let provider_ids: Vec<_> = providers
        .into_iter()
        .filter_map(|provider| provider.metadata()?.provider_id.clone())
        .collect();

    assert_eq!(
        provider_ids,
        vec!["relay-pq".to_string(), "relay-classic".to_string()]
    );
    assert!(matches!(summary.status, PolicyStatus::Met));
    assert_eq!(summary.selected_soranet_total, 2);
    assert_eq!(summary.selected_pq, 1);
    assert!(summary.fallback_reason.is_none());
}
