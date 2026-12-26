//! Production router throughput for complete MCP requests over an applied genesis fixture.

use std::{
    net::SocketAddr,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use axum::{
    Router,
    body::{Body, Bytes},
    http::{HeaderMap, Request, StatusCode, header},
};
use http_body_util::BodyExt as _;
use iroha_torii_shared::mcp as wire;
use norito::json::{self, Value};
use tower::ServiceExt as _;

use super::{
    ALLOCATED_BYTES, ALLOCATIONS, COUNT_ALLOCATIONS, build_in_process, measured_duration,
    process_cpu_time,
};

const HEALTH_URI: &str = "iroha://node/health";

/// A prepared MCP request. Encoding the client-side payload precedes measurement.
struct Probe {
    method: &'static str,
    mirrored: Option<String>,
    json: Bytes,
}

impl Probe {
    fn new(method: &'static str) -> Self {
        let mut capabilities = json::Map::new();
        let (mut params, name) = match method {
            "tools/call" => (
                norito::json!({"name": "iroha.health"}),
                Some("iroha.health"),
            ),
            "resources/read" => (norito::json!({"uri": HEALTH_URI}), Some(HEALTH_URI)),
            "tools/call_batch" => {
                capabilities.insert(
                    "extensions".into(),
                    norito::json!({"org.hyperledger.iroha/tools": {}}),
                );
                let calls = vec![norito::json!({"name": "iroha.health"}); 4];
                (norito::json!({"calls": calls}), None)
            }
            _ => (norito::json!({}), None),
        };
        let metadata = json::Map::from([
            (
                wire::META_PROTOCOL_VERSION.to_owned(),
                Value::from(wire::MODERN_PROTOCOL_VERSION),
            ),
            (
                wire::META_CLIENT_CAPABILITIES.to_owned(),
                Value::Object(capabilities),
            ),
            (
                wire::META_CLIENT_INFO.to_owned(),
                norito::json!({"name": "torii-http-stack", "version": "1"}),
            ),
        ]);
        params
            .as_object_mut()
            .expect("MCP parameters are an object")
            .insert("_meta".into(), Value::Object(metadata));
        let envelope = norito::json!({
            "jsonrpc": "2.0", "id": 1, "method": method, "params": params
        });
        Self {
            method,
            mirrored: name.map(wire::encode_mirrored_header_value),
            json: json::to_vec(&envelope).expect("valid MCP request").into(),
        }
    }

    async fn send(&self, router: &Router) -> Bytes {
        let mut request = Request::post("/v1/mcp")
            .header(header::HOST, "127.0.0.1")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header(wire::HEADER_PROTOCOL_VERSION, wire::MODERN_PROTOCOL_VERSION)
            .header(wire::HEADER_METHOD, self.method);
        if let Some(name) = &self.mirrored {
            request = request.header(wire::HEADER_NAME, name);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(self.json.clone()))
                    .expect("valid request"),
            )
            .await
            .expect("infallible router");
        assert_eq!(response.status(), StatusCode::OK, "{}", self.method);
        assert_json_media_type(response.headers());
        response
            .into_body()
            .collect()
            .await
            .expect("complete MCP response")
            .to_bytes()
    }

    fn check(&self, body: &[u8]) {
        let value: Value = json::from_slice(body).expect("valid MCP response JSON");
        assert_eq!(value["jsonrpc"].as_str(), Some("2.0"));
        assert_eq!(value["id"].as_u64(), Some(1));
        assert!(
            value.get("error").is_none(),
            "{}: {:?}",
            self.method,
            value.get("error")
        );
        let result = value
            .get("result")
            .expect("successful MCP response includes result");
        assert_eq!(
            result.get("resultType").and_then(Value::as_str),
            Some("complete")
        );
        let health = |result: &Value| {
            assert_eq!(result.get("isError").and_then(Value::as_bool), Some(false));
            assert_eq!(
                result
                    .pointer("/structuredContent/status")
                    .and_then(Value::as_u64),
                Some(200)
            );
            assert_eq!(
                result
                    .pointer("/structuredContent/body")
                    .and_then(Value::as_str),
                Some("Healthy")
            );
        };
        match self.method {
            "server/discover" => assert!(
                result
                    .get("supportedVersions")
                    .and_then(Value::as_array)
                    .unwrap()
                    .contains(&Value::from(wire::MODERN_PROTOCOL_VERSION))
            ),
            "tools/list" => assert_eq!(result["tools"].as_array().unwrap().len(), 16),
            "resources/list" => assert!(
                result["resources"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["uri"].as_str() == Some(HEALTH_URI))
            ),
            "tools/call" => health(result),
            "resources/read" => {
                let content = &result["contents"][0];
                assert_eq!(content["uri"].as_str(), Some(HEALTH_URI));
                let text: Value = json::from_str(content["text"].as_str().unwrap()).unwrap();
                assert_eq!(text.as_str(), Some("Healthy"));
            }
            "tools/call_batch" => {
                let items = result["results"].as_array().unwrap();
                assert_eq!(items.len(), 4);
                for item in items {
                    health(&item["result"]);
                }
            }
            _ => unreachable!("known benchmark probe"),
        }
    }
}

fn assert_json_media_type(headers: &HeaderMap) {
    let content_type = headers[header::CONTENT_TYPE]
        .to_str()
        .expect("text media type");
    let essence = content_type.split(';').next().unwrap_or_default().trim();
    assert!(
        essence.eq_ignore_ascii_case("application/json"),
        "{content_type}"
    );
}

pub(super) fn run() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Tokio runtime");
    let app = runtime.block_on(async { build_in_process() });
    let filter = std::env::var("TORII_HTTP_STACK_PROBES").ok();
    for method in [
        "server/discover",
        "tools/list",
        "resources/list",
        "tools/call",
        "resources/read",
        "tools/call_batch",
    ] {
        if filter
            .as_ref()
            .is_some_and(|filter| !filter.split(',').any(|v| v.trim() == method))
        {
            continue;
        }
        let probe = Probe::new(method);
        runtime.block_on(measure("mcp", &probe, || probe.send(&app.router)));
    }
    runtime.block_on(app.runtime.shutdown());
}

/// Run an isolated allocation sample followed by timed requests on the same warmed fixture.
async fn measure<F: Future<Output = Bytes>>(
    mode: &str,
    probe: &Probe,
    mut send: impl FnMut() -> F,
) {
    const ALLOCATION_SAMPLES: u64 = 32;
    let first_cpu_start = process_cpu_time();
    let first_start = Instant::now();
    let expected = send().await;
    let first_wall = first_start.elapsed();
    let first_cpu = process_cpu_time()
        .checked_sub(first_cpu_start)
        .expect("process CPU time never decreases");
    probe.check(&expected);
    let body_digest = blake3::hash(&expected);
    eprintln!(
        "torii_http_stack mode={mode} first={} bytes={} body_blake3={} first_wall_us={:.3} first_cpu_us={:.3}",
        probe.method,
        expected.len(),
        body_digest,
        first_wall.as_secs_f64() * 1e6,
        first_cpu.as_secs_f64() * 1e6,
    );
    let mut responses = Vec::with_capacity(ALLOCATION_SAMPLES as usize);
    let allocations_before = ALLOCATIONS.load(Ordering::Relaxed);
    let bytes_before = ALLOCATED_BYTES.load(Ordering::Relaxed);
    COUNT_ALLOCATIONS.store(true, Ordering::Relaxed);
    for _ in 0..ALLOCATION_SAMPLES {
        responses.push(send().await);
    }
    COUNT_ALLOCATIONS.store(false, Ordering::Relaxed);
    let allocations = ALLOCATIONS.load(Ordering::Relaxed) - allocations_before;
    let bytes = ALLOCATED_BYTES.load(Ordering::Relaxed) - bytes_before;
    for response in &responses {
        if *response != expected {
            probe.check(response);
        }
    }
    responses.clear();
    let mut cpu = Duration::ZERO;
    let mut wall = Duration::ZERO;
    let mut requests = 0u64;
    let duration = measured_duration();
    eprintln!("torii_http_stack mode={mode} ready={}", probe.method);
    while requests == 0 || wall < duration {
        let start_cpu = process_cpu_time();
        let start = Instant::now();
        for _ in 0..8 {
            responses.push(send().await);
        }
        wall += start.elapsed();
        cpu += process_cpu_time()
            .checked_sub(start_cpu)
            .expect("process CPU time never decreases");
        for response in &responses {
            // Routed targets can return per-request headers. Validate full replies
            // outside the timer so client JSON parsing does not enter the measurement.
            if *response != expected {
                probe.check(response);
            }
            requests += 1;
        }
        responses.clear();
    }
    eprintln!(
        "torii_http_stack mode={mode} method={} requests={requests} bytes={} wall_us_per_request={:.3} cpu_us_per_request={:.3} allocations_per_request={:.1} allocated_bytes_per_request={:.0}",
        probe.method,
        expected.len(),
        wall.as_secs_f64() * 1e6 / requests as f64,
        cpu.as_secs_f64() * 1e6 / requests as f64,
        allocations as f64 / ALLOCATION_SAMPLES as f64,
        bytes as f64 / ALLOCATION_SAMPLES as f64
    );
}

pub(super) async fn run_socket(address: SocketAddr) {
    let client = reqwest::Client::builder()
        .no_proxy()
        .http1_only()
        .build()
        .expect("loopback HTTP client");
    // Establish the keep-alive connection after Torii has initialized its listener.
    // The liveness route does not initialize the MCP catalog.
    let ready = client
        .get(format!("http://{address}/livez"))
        .send()
        .await
        .expect("loopback liveness request");
    assert_eq!(ready.status(), StatusCode::OK);
    ready.bytes().await.expect("complete liveness response");

    let filter = std::env::var("TORII_HTTP_STACK_PROBES").unwrap_or_else(|_| "tools/call".into());
    let url = format!("http://{address}/v1/mcp");
    for name in filter.split(',').map(str::trim) {
        let method = match name {
            "tools/call" => "tools/call",
            "tools/list" => "tools/list",
            _ => panic!("unsupported MCP socket probe `{name}`"),
        };
        let probe = Probe::new(method);
        let send = || async {
            let mut request = client
                .post(&url)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header(wire::HEADER_PROTOCOL_VERSION, wire::MODERN_PROTOCOL_VERSION)
                .header(wire::HEADER_METHOD, probe.method);
            if let Some(name) = &probe.mirrored {
                request = request.header(wire::HEADER_NAME, name);
            }
            let response = request
                .body(probe.json.clone())
                .send()
                .await
                .expect("MCP request over loopback");
            assert_eq!(response.status(), StatusCode::OK);
            assert_json_media_type(response.headers());
            response
                .bytes()
                .await
                .expect("complete loopback MCP response")
        };
        measure("mcp_socket", &probe, send).await;
    }
}
