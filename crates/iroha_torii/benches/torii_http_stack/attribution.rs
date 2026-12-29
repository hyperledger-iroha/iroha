//! Validate warm-up responses and compare HTTP middleware and socket latency.
//! Only the duration vector is read, outside the timed window. No request or
//! registry-wide scrape is needed, even for the mixed liveness workload.

use std::{collections::BTreeMap, time::Duration};

use prometheus::{HistogramVec, core::Collector as _};

use iroha_torii_shared::{ErrorEnvelope, status::StatusFailureReason};

/// A transient refusal must never define a successful benchmark response.
pub(crate) fn expected_status(probe: &str) -> u16 {
    match probe {
        "livez" | "health" | "api_version" | "status" | "status_weighted" | "metrics" => 200,
        "pipeline_miss" | "not_found" => 404,
        name => panic!("missing expected HTTP status for {name}"),
    }
}

/// Only a typed State refusal or deadline is admissible during status setup.
/// Every mode must observe the expected HTTP response before timing the probe.
#[derive(Default)]
pub(crate) struct Warmup {
    requests: usize,
    busy: usize,
    expired: usize,
    body_length: Option<usize>,
}

impl Warmup {
    pub(crate) fn observe(&mut self, probe: &str, actual: u16, body: &[u8]) -> bool {
        self.requests += 1;
        if matches!(probe, "status" | "status_weighted") && actual == 503 {
            let error: ErrorEnvelope = norito::json::from_slice(body).expect("JSON status refusal");
            match StatusFailureReason::from_code(error.code()) {
                Some(StatusFailureReason::StateBusy) => self.busy += 1,
                Some(StatusFailureReason::DeadlineElapsed) => self.expired += 1,
                _ => panic!("unexpected status refusal: {}", error.code()),
            }
            return false;
        }
        assert_eq!(
            actual,
            expected_status(probe),
            "unexpected {probe} warmup status, body = {}",
            String::from_utf8_lossy(body)
        );
        // An unmounted route also returns 404. Check the typed miss once.
        if probe == "pipeline_miss" && self.body_length.is_none() {
            let error: ErrorEnvelope =
                norito::json::from_slice(body).expect("JSON transaction status error");
            assert_eq!(
                error.code(),
                iroha_torii_shared::PIPELINE_TRANSACTION_STATUS_NOT_FOUND_CODE
            );
        }
        self.body_length = Some(body.len());
        true
    }

    pub(crate) fn finish(self, probe: &str, concurrency: usize) -> usize {
        if self.busy != 0 || self.expired != 0 {
            eprintln!(
                "torii_http_stack mode=warmup probe={probe} concurrency={concurrency} requests={} status_state_busy={} status_deadline_elapsed={}",
                self.requests, self.busy, self.expired,
            );
        }
        self.body_length.expect("no successful warmup responses")
    }
}

#[test]
fn status_setup_never_learns_a_refusal_as_the_expected_response() {
    for name in ["status", "status_weighted"] {
        let mut warmup = Warmup::default();
        for code in ["status_state_busy", "status_deadline_elapsed"] {
            let body = norito::json::to_vec(&ErrorEnvelope::new(code, "setup")).unwrap();
            assert!(!warmup.observe(name, 503, &body));
        }
        assert_eq!(
            (warmup.busy, warmup.expired, warmup.body_length),
            (1, 1, None)
        );
        assert!(warmup.observe(name, 200, b"{}"));
        assert_eq!(warmup.finish(name, 1), 2);
        assert_eq!(expected_status(name), 200);
    }
    assert_eq!(expected_status("not_found"), 404);
    assert_eq!(expected_status("pipeline_miss"), 404);
}

#[test]
#[should_panic(expected = "no successful warmup responses")]
fn refusal_only_warmup_cannot_start_a_timed_phase() {
    let mut warmup = Warmup::default();
    let body = norito::json::to_vec(&ErrorEnvelope::new("status_state_busy", "setup")).unwrap();
    warmup.observe("status", 503, &body);
    warmup.finish("status", 1);
}

#[test]
#[should_panic(expected = "unexpected status refusal")]
fn unavailable_history_cannot_be_ignored_during_setup() {
    let body =
        norito::json::to_vec(&ErrorEnvelope::new("status_state_unavailable", "setup")).unwrap();
    Warmup::default().observe("status", 503, &body);
}

#[derive(Default)]
struct Counts {
    requests: u64,
    above: BTreeMap<Duration, u64>,
}

fn snapshot(histograms: &HistogramVec, path: &str) -> Counts {
    let mut counts = Counts::default();
    // A single path can have multiple representations, including refusals.
    for family in histograms.collect() {
        for sample in family.get_metric() {
            if !sample
                .get_label()
                .iter()
                .any(|label| label.name() == "route_template" && label.value() == path)
            {
                continue;
            }
            let histogram = sample.get_histogram();
            let requests = histogram.get_sample_count();
            counts.requests += requests;
            for bucket in histogram.get_bucket() {
                let threshold = Duration::from_secs_f64(bucket.upper_bound());
                *counts.above.entry(threshold).or_default() += requests - bucket.cumulative_count();
            }
        }
    }
    counts
}

pub(crate) struct Window<'a> {
    histograms: &'a HistogramVec,
    path: &'a str,
    before: Counts,
}

impl<'a> Window<'a> {
    pub(crate) fn start(histograms: &'a HistogramVec, path: &'a str) -> Self {
        Self {
            histograms,
            path,
            before: snapshot(histograms, path),
        }
    }

    fn finish(self) -> Counts {
        let mut delta = snapshot(self.histograms, self.path);
        delta.requests -= self.before.requests;
        for (threshold, count) in self.before.above {
            *delta
                .above
                .get_mut(&threshold)
                .expect("stable HTTP buckets") -= count;
        }
        delta
    }

    /// The socket distribution excludes unexpected statuses. The middleware
    /// histogram includes them, so compare tails only when `unexpected` is zero.
    pub(crate) fn report(
        self,
        workload: &str,
        probe: &str,
        concurrency: usize,
        sorted: &[Duration],
        unexpected: u64,
    ) {
        let counts = self.finish();
        let expected = u64::try_from(sorted.len()).expect("sample count fits");
        assert_eq!(
            counts.requests,
            expected + unexpected,
            "HTTP sample count for {probe}"
        );
        for (threshold, server_gt) in counts.above {
            // Prometheus cumulative buckets include the upper bound.
            let client_gt = sorted.len() - sorted.partition_point(|latency| *latency <= threshold);
            eprintln!(
                "torii_http_stack mode=latency_attribution workload={workload} probe={probe} concurrency={concurrency} threshold_us={} server_total={} server_gt={server_gt} client_expected={expected} client_gt={client_gt} unexpected={unexpected}",
                threshold.as_micros(),
                counts.requests,
            );
        }
    }
}

#[test]
fn phase_excludes_warmup_and_other_routes_but_includes_new_representations() {
    let histograms = HistogramVec::new(
        prometheus::HistogramOpts::new("request_seconds", "Test duration")
            .buckets(vec![0.005, 0.01]),
        &["route_template", "representation"],
    )
    .unwrap();
    let status = histograms.with_label_values(&["/status", "json"]);
    status.observe(0.02);
    let window = Window::start(&histograms, "/status");
    let report = Window::start(&histograms, "/status");
    histograms
        .with_label_values(&["/metrics", "text"])
        .observe(0.1);
    histograms
        .with_label_values(&["/status", "error"])
        .observe(0.02);
    status.observe(0.005);
    status.observe(0.01);
    let delta = window.finish();
    assert_eq!(delta.requests, 3);
    assert_eq!(delta.above[&Duration::from_millis(5)], 2);
    assert_eq!(delta.above[&Duration::from_millis(10)], 1);
    report.report(
        "socket",
        "status",
        1,
        &[Duration::from_millis(5), Duration::from_millis(10)],
        1,
    );
}
