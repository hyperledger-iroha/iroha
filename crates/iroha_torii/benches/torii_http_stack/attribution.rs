//! Compare the existing HTTP middleware histogram with socket latency samples.
//! Only the duration vector is read, outside the timed window. No request or
//! registry-wide scrape is needed, even for the mixed liveness workload.

use std::{collections::BTreeMap, time::Duration};

use prometheus::{HistogramVec, core::Collector as _};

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
