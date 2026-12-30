//! HTTP polling utilities for `iroha_monitor`.
//!
//! One task per peer polls status, metrics and consensus concurrently using a
//! shared client. Every request has a body cap and an absolute deadline.
//! Dropping the fetcher cancels all pending requests.
use eyre::Result;
pub use iroha_torii_shared::status::Status as StatusPayload;
use norito::json;
use reqwest::StatusCode;
use std::time::Duration;
use tokio::{sync::mpsc, task::JoinSet};

mod http;
pub(crate) use http::PollingClient;
mod demo;
pub(crate) use demo::stub_snapshot;
pub const STATUS_HTTP_TIMEOUT: Duration = Duration::from_secs(2);
pub const METRICS_HTTP_TIMEOUT: Duration = Duration::from_secs(2);
pub const STATUS_BODY_LIMIT: usize = 128 * 1024;
pub const METRICS_BODY_LIMIT: usize = 512 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Critical,
}
impl NoticeLevel {
    pub const fn priority(self) -> u8 {
        match self {
            Self::Info => 0,
            Self::Warning => 1,
            Self::Critical => 2,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    StatusFetchFailed,
    StatusUnavailable,
    StatusPayloadTooLarge,
    StatusParseFailed,
    MetricsFetchFailed,
    MetricsTransportFailed,
    MetricsUnavailable,
    MetricsPayloadTooLarge,
    MetricsParseFailed,
    SmHelpersAdvertised,
    SmOpensslPreviewEnabled,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerNotice {
    pub level: NoticeLevel,
    pub kind: NoticeKind,
    pub message: String,
}
impl PeerNotice {
    fn info(kind: NoticeKind, message: impl Into<String>) -> Self {
        Self {
            level: NoticeLevel::Info,
            kind,
            message: message.into(),
        }
    }
    fn warning(kind: NoticeKind, message: impl Into<String>) -> Self {
        Self {
            level: NoticeLevel::Warning,
            kind,
            message: message.into(),
        }
    }
    fn critical(kind: NoticeKind, message: impl Into<String>) -> Self {
        Self {
            level: NoticeLevel::Critical,
            kind,
            message: message.into(),
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetricsSnapshot {
    pub gas_used: Option<u64>,
    pub fee_units: Option<u64>,
    pub fee_scale: Option<u64>,
}
#[derive(Debug, Clone, Default)]
pub struct PeerSnapshot {
    pub details: crate::consensus::Details,
    pub status: Option<StatusPayload>,
    pub metrics: MetricsSnapshot,
    pub latency: Option<Duration>,
    pub notices: Vec<PeerNotice>,
}
impl PeerSnapshot {
    /// A service can be reachable even while its status request times out.
    pub(crate) fn received_response(&self) -> bool {
        self.status.is_some()
            || self.metrics != MetricsSnapshot::default()
            || self.details.responded
            || self.notices.iter().any(|n| {
                !matches!(
                    n.kind,
                    NoticeKind::StatusFetchFailed | NoticeKind::MetricsTransportFailed
                )
            })
    }
    pub fn primary_notice(&self) -> Option<&PeerNotice> {
        self.notices
            .iter()
            // Report why status is missing before an equally severe scrape error.
            .max_by_key(|notice| {
                (
                    notice.level.priority(),
                    matches!(
                        notice.kind,
                        NoticeKind::StatusUnavailable
                            | NoticeKind::StatusParseFailed
                            | NoticeKind::StatusPayloadTooLarge
                    ),
                )
            })
    }
}
#[derive(Debug, Clone)]
pub struct PeerUpdate {
    pub index: usize,
    pub snapshot: PeerSnapshot,
}
pub struct PeerFetcher {
    rx: mpsc::Receiver<PeerUpdate>,
    // Dropping the set aborts all outstanding requests.
    workers: JoinSet<()>,
}
impl PeerFetcher {
    pub fn new(
        endpoints: Vec<String>,
        interval: Duration,
        operator: Option<crate::operator::Operator>,
    ) -> Result<Self> {
        let client = PollingClient::new()?;
        let operator = operator.map(std::sync::Arc::new);
        let (tx, rx) = mpsc::channel::<PeerUpdate>(endpoints.len().max(1) * 2);
        let mut workers = JoinSet::new();
        let started = tokio::time::Instant::now();
        for (index, endpoint) in endpoints.into_iter().enumerate() {
            let tx = tx.clone();
            let client = client.clone();
            let operator = operator.clone();
            workers.spawn(async move {
                let endpoint = endpoint.trim_end_matches('/');
                let stub = parse_stub_descriptor(endpoint);
                let mut ticker = tokio::time::interval_at(started, interval);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    let tick = ticker.tick().await;
                    let update = if let Some(stub) = stub {
                        PeerUpdate {
                            index,
                            snapshot: stub_snapshot(
                                stub.peer_index,
                                stub.total_peers,
                                tick - started,
                            ),
                        }
                    } else {
                        let (mut update, details) = tokio::join!(
                            fetch_once(&client, index, endpoint),
                            crate::consensus::poll(&client, endpoint, operator.as_deref()),
                        );
                        update.snapshot.details = details;
                        update
                    };
                    if tx.send(update).await.is_err() {
                        break;
                    }
                }
            });
        }
        Ok(Self { rx, workers })
    }
    /// Report a worker panic even if other peers keep sending updates or
    /// the last sender closes during unwinding before its task can be joined.
    pub async fn recv(&mut self) -> Option<PeerUpdate> {
        loop {
            tokio::select! {
                biased;
                Some(outcome) = self.workers.join_next() => {
                    if let Err(error) = outcome && error.is_panic() {
                        std::panic::resume_unwind(error.into_panic());
                    }
                }
                Some(update) = self.rx.recv() => return Some(update),
                else => return None,
            }
        }
    }
}
async fn fetch_once(client: &PollingClient, index: usize, endpoint: &str) -> PeerUpdate {
    let mut notices = Vec::new();
    let status_url = format!("{endpoint}/status");
    let metrics_url = format!("{endpoint}/metrics");
    let (status_result, metrics_result) = tokio::join!(
        fetch_status(client, &status_url),
        fetch_metrics(client, &metrics_url),
    );
    let (status, latency) = match status_result {
        Ok((payload, latency)) => {
            if payload.crypto.sm_helpers_available {
                notices.push(PeerNotice::info(
                    NoticeKind::SmHelpersAdvertised,
                    "peer advertises SM helpers",
                ));
            }
            if payload.crypto.sm_openssl_preview_enabled {
                notices.push(PeerNotice::info(
                    NoticeKind::SmOpensslPreviewEnabled,
                    "peer enables SM OpenSSL preview",
                ));
            }
            (Some(payload), Some(latency))
        }
        Err(notice) => {
            notices.push(notice);
            (None, None)
        }
    };
    let metrics = match metrics_result {
        Ok(metrics) => metrics,
        Err(notice) => {
            notices.push(notice);
            MetricsSnapshot::default()
        }
    };
    PeerUpdate {
        index,
        snapshot: PeerSnapshot {
            status,
            metrics,
            latency,
            notices,
            details: crate::consensus::Details::default(),
        },
    }
}
async fn fetch_status(
    client: &PollingClient,
    url: &str,
) -> std::result::Result<(StatusPayload, Duration), PeerNotice> {
    let deadline = tokio::time::Instant::now() + STATUS_HTTP_TIMEOUT;
    let first = client
        .get(url, STATUS_BODY_LIMIT, STATUS_HTTP_TIMEOUT)
        .await;
    // A State publication can briefly prevent a classified snapshot. Retry
    // only this public read once, sharing its original deadline. Even if the
    // retry times out, the first HTTP response established reachability.
    let response = if let Err(busy) = &first
        && let Some(delay) = busy.busy_retry_delay()
        && delay < deadline.saturating_duration_since(tokio::time::Instant::now())
    {
        let retry = async {
            tokio::time::sleep(delay).await;
            client
                .get(url, STATUS_BODY_LIMIT, STATUS_HTTP_TIMEOUT)
                .await
        };
        match tokio::time::timeout_at(deadline, retry).await {
            Ok(Err(error)) if !error.responded => first,
            Ok(result) => result,
            Err(_) => first,
        }
    } else {
        first
    }
    .map_err(|err| {
        let message = format!("GET {url} failed: {err}");
        if err.responded {
            PeerNotice::warning(NoticeKind::StatusUnavailable, message)
        } else {
            PeerNotice::critical(NoticeKind::StatusFetchFailed, message)
        }
    })?;
    if response.truncated {
        return Err(PeerNotice::warning(
            NoticeKind::StatusPayloadTooLarge,
            format!("GET {url} body exceeds {STATUS_BODY_LIMIT} bytes"),
        ));
    }
    // The shared Torii type requires a complete document, including the
    // {secs, nanos} uptime object. An empty HTTP 200 is a decode error too.
    let payload = json::from_slice(&response.body).map_err(|err| {
        PeerNotice::warning(
            NoticeKind::StatusParseFailed,
            format!("status payload parse failed for {url}: {err}"),
        )
    })?;
    Ok((payload, response.latency))
}
async fn fetch_metrics(
    client: &PollingClient,
    url: &str,
) -> std::result::Result<MetricsSnapshot, PeerNotice> {
    let response = client
        .get_inspecting(
            url,
            METRICS_BODY_LIMIT,
            METRICS_HTTP_TIMEOUT,
            Some(StatusCode::SERVICE_UNAVAILABLE),
        )
        .await
        .map_err(|err| {
            if err.http_status() == Some(StatusCode::FORBIDDEN) {
                PeerNotice::info(
                    NoticeKind::MetricsUnavailable,
                    "optional /metrics restricted (403)",
                )
            } else {
                PeerNotice::warning(
                    if err.responded {
                        NoticeKind::MetricsFetchFailed
                    } else {
                        NoticeKind::MetricsTransportFailed
                    },
                    format!("GET {url} failed: {err}"),
                )
            }
        })?;
    if response.status == StatusCode::SERVICE_UNAVAILABLE {
        // Operator telemetry deliberately omits /metrics. Torii distinguishes
        // that profile restriction from a failed scrape by its envelope code.
        if !response.truncated
            && json::from_slice::<iroha_torii_shared::ErrorEnvelope>(&response.body)
                .is_ok_and(|envelope| envelope.code() == "telemetry_profile_restricted")
        {
            return Err(PeerNotice::info(
                NoticeKind::MetricsUnavailable,
                "optional /metrics disabled by telemetry profile",
            ));
        }
        return Err(PeerNotice::warning(
            NoticeKind::MetricsFetchFailed,
            format!("GET {url} failed: server returned {}", response.status),
        ));
    }
    if response.truncated {
        return Err(PeerNotice::warning(
            NoticeKind::MetricsPayloadTooLarge,
            format!("GET {url} body exceeds {METRICS_BODY_LIMIT} bytes"),
        ));
    }
    let body = response.body;
    let text = String::from_utf8_lossy(&body);
    parse_prometheus_metrics(&text).ok_or_else(|| {
        PeerNotice::warning(
            NoticeKind::MetricsParseFailed,
            format!("metrics payload parse failed for {url}"),
        )
    })
}
fn parse_prometheus_metrics(text: &str) -> Option<MetricsSnapshot> {
    let mut metrics = MetricsSnapshot::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Validate every sample, but only parse the three displayed counters.
        let (key, values) = line.split_once(char::is_whitespace)?;
        let value = values.split_whitespace().next()?;
        let field = match key {
            "block_gas_used" => &mut metrics.gas_used,
            "block_fee_total_units" => &mut metrics.fee_units,
            "block_fee_total_scale" => &mut metrics.fee_scale,
            _ => continue,
        };
        if let Ok(parsed) = value.parse() {
            *field = Some(parsed);
        }
    }
    (metrics != MetricsSnapshot::default()).then_some(metrics)
}
pub struct StubCluster {
    urls: Vec<String>,
}
impl StubCluster {
    pub fn urls(&self) -> &[String] {
        &self.urls
    }
}
pub async fn spawn_stub_cluster(count: usize) -> Result<StubCluster> {
    let mut urls = Vec::with_capacity(count);
    for idx in 0..count {
        urls.push(format!("stub://peer/{}/{count}", idx + 1));
    }
    Ok(StubCluster { urls })
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StubDescriptor {
    peer_index: usize,
    total_peers: usize,
}
fn parse_stub_descriptor(endpoint: &str) -> Option<StubDescriptor> {
    let (index, count) = endpoint.strip_prefix("stub://peer/")?.split_once('/')?;
    let peer_index = index.parse().ok()?;
    let total_peers = count.parse().ok()?;
    (1..=total_peers)
        .contains(&peer_index)
        .then_some(StubDescriptor {
            peer_index,
            total_peers,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_prometheus_extracts_expected_metrics() {
        let text = "# HELP\nblock_gas_used 123\nblock_fee_total_units 456\nblock_fee_total_scale 3\nother_metric 1";
        let metrics = parse_prometheus_metrics(text).unwrap();
        assert_eq!(metrics.gas_used, Some(123));
        assert_eq!(metrics.fee_units, Some(456));
        assert_eq!(metrics.fee_scale, Some(3));
    }
    #[test]
    fn parse_prometheus_skips_non_integer_samples() {
        let text = "block_gas_used 12.5\nblock_gas_used 42\nblock_fee_total_units NaN\nblock_fee_total_units 24\nblock_fee_total_scale oops\nblock_fee_total_scale 2";
        let metrics = parse_prometheus_metrics(text).unwrap();
        assert_eq!(metrics.gas_used, Some(42));
        assert_eq!(metrics.fee_units, Some(24));
        assert_eq!(metrics.fee_scale, Some(2));
    }
    #[test]
    fn metrics_keep_last_valid_sample_and_check_trailing_lines() {
        let text = "block_gas_used 4\nblock_fee_total_units 3\nblock_fee_total_scale 2\n\
                    # duplicate and unrelated samples\nblock_gas_used 5\nblock_gas_used NaN\n\
                    block_gas_used{peer=\"other\"} 7\n";
        assert_eq!(
            parse_prometheus_metrics(text),
            Some(MetricsSnapshot {
                gas_used: Some(5),
                fee_units: Some(3),
                fee_scale: Some(2),
            })
        );
        assert_eq!(parse_prometheus_metrics(&format!("{text}malformed")), None);
    }
    #[test]
    fn metrics_preserve_unknown_values_and_accept_prometheus_whitespace() {
        for text in ["", "# HELP", "unrelated 4", "block_gas_used NaN"] {
            assert_eq!(parse_prometheus_metrics(text), None);
        }
        let parsed = parse_prometheus_metrics("block_gas_used\t 0 1670000000000\n").unwrap();
        assert_eq!(parsed.gas_used, Some(0));
        assert_eq!(parsed.fee_scale, None);
    }
    #[test]
    fn stub_descriptor_parses_expected_format() {
        let descriptor = parse_stub_descriptor("stub://peer/2/5").unwrap();
        assert_eq!(descriptor.peer_index, 2);
        assert_eq!(descriptor.total_peers, 5);
        for invalid in [
            "stub://peer/0/5",
            "stub://peer/2/1",
            "stub://other/1/2",
            "stub://peer/1",
        ] {
            assert!(parse_stub_descriptor(invalid).is_none());
        }
    }
    #[tokio::test]
    async fn spawn_lite_peers_share_a_ledger_and_have_distinct_endpoints() {
        let cluster = spawn_stub_cluster(4).await.unwrap();
        let mut fetcher =
            PeerFetcher::new(cluster.urls().to_vec(), Duration::from_secs(60), None).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..4 {
            let update = tokio::time::timeout(Duration::from_secs(1), fetcher.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(seen.insert(&cluster.urls()[update.index]));
            let status = update.snapshot.status.unwrap();
            assert_eq!(status.peers, 3);
            assert_eq!(status.blocks, 43);
            assert!(update.snapshot.notices.is_empty());
        }
    }
}

#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
pub(crate) use lifecycle_tests::finish_server;

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;
