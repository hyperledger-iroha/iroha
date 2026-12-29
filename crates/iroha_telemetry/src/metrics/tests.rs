use norito::{NoritoDeserialize, from_bytes, to_bytes};

use super::*;

macro_rules! labeled_metric_value {
    ($metric:expr, $labels:expr) => {
        $metric.with_label_values($labels).get()
    };
}

macro_rules! assert_labeled_metric_eq {
    ($metric:expr, $labels:expr, $expected:expr $(, $message:expr)*) => {
        assert_eq!(
            labeled_metric_value!($metric, $labels),
            $expected
            $(, $message)*
        );
    };
}

fn find_metric_line<'a>(dump: &'a str, prefix: &str) -> &'a str {
    dump.lines()
        .find(|line| line.starts_with(prefix))
        .unwrap_or_else(|| panic!("metric line starting with `{prefix}` not found"))
}

fn parse_metric_value(line: &str) -> f64 {
    line.split_whitespace()
        .last()
        .unwrap_or_else(|| panic!("metric line `{line}` missing value"))
        .parse::<f64>()
        .unwrap_or_else(|err| panic!("invalid metric value `{line}`: {err}"))
}

#[test]
fn metric_factory_registers_collectors_during_construction() {
    let registry = Registry::new();
    let metadata = MetricMetadata::new();
    let factory = MetricFactory::new(&registry, &metadata);
    let counter = factory.counter();
    let gauge = factory.gauge_vec(&["kind"]);
    let histogram = factory.histogram(vec![1.0, 2.0]);

    counter.inc();
    gauge.with_label_values(&["sample"]).set(2);
    histogram.observe(1.5);
    let families = registry.gather();
    let names: BTreeSet<_> = families.iter().map(|family| family.name()).collect();

    assert_eq!(names, BTreeSet::from(["isi", "isi_times", "txs"]));
}

fn sample_lane_teu_status() -> NexusLaneTeuStatus {
    NexusLaneTeuStatus {
        capacity: 20,
        committed: 10,
        starvation_bound_slots: 4,
        block_height: 1,
        tx_vertices: 1,
        ..NexusLaneTeuStatus::default()
    }
}

fn sample_dataspace_teu_status() -> NexusDataspaceTeuStatus {
    NexusDataspaceTeuStatus {
        fault_tolerance: 1,
        backlog: 1,
        ..NexusDataspaceTeuStatus::default()
    }
}

#[test]
fn dataspace_teu_status_roundtrips_fault_tolerance() {
    let mut status = sample_dataspace_teu_status();
    status.fault_tolerance = 2;

    let bytes = to_bytes(&status).expect("serialize status");
    let archived = from_bytes(&bytes).expect("deserialize status");
    let decoded = NexusDataspaceTeuStatus::deserialize(archived);

    assert_eq!(decoded.fault_tolerance, status.fault_tolerance);
}

#[test]
fn recent_rejected_transactions_prune_after_window() {
    let metrics = Metrics::default();
    metrics.record_rejected_transactions(2, 1_000);
    metrics.record_rejected_transactions(3, 2_000);

    assert_eq!(metrics.last_rejection_at_ms(), Some(2_000));
    assert_eq!(metrics.txs_rejected_recent_5m(2_500), 5);
    assert_eq!(metrics.txs_rejected_recent_5m(302_000), 3);
    assert_eq!(metrics.txs_rejected_recent_5m(303_000), 0);
}

#[test]
fn da_receipt_metrics_retain_only_the_latest_epoch_per_lane() {
    let metrics = Metrics::default();
    metrics.record_da_receipt_outcome(7, 3, 5, "attacker-controlled", false);
    metrics.set_da_receipt_cursor(7, 3, 5);
    metrics.set_da_receipt_cursor(7, 3, 4);
    metrics.set_da_receipt_cursor(7, 2, u64::MAX);
    metrics.set_da_receipt_cursor(7, 4, 1);

    let status = metrics.da_receipt_cursor_status();
    assert_eq!(status.len(), 1);
    assert_eq!(status[0].lane_id, 7);
    assert_eq!(status[0].epoch, 4);
    assert_eq!(status[0].highest_sequence, 1);
    assert_labeled_metric_eq!(metrics.torii_da_receipts_total, &["unknown", "7"], 1);
    assert_labeled_metric_eq!(metrics.torii_da_receipt_epoch, &["7"], 4);
    assert_labeled_metric_eq!(metrics.torii_da_receipt_highest_sequence, &["7"], 1);
    assert!(
        metrics
            .torii_da_receipts_total
            .collect()
            .iter()
            .flat_map(prometheus::proto::MetricFamily::get_metric)
            .flat_map(prometheus::proto::Metric::get_label)
            .all(|label| label.name() != "epoch"),
        "epoch must be a gauge value, never a Prometheus label"
    );
}

#[test]
fn da_receipt_metric_lanes_are_capped_prunable_and_poison_tolerant() {
    let metrics = Metrics::default();
    for lane_id in 0..u32::try_from(MAX_ACTIVE_EXECUTION_LANES).expect("bound fits u32") {
        metrics.set_da_receipt_cursor(lane_id, 1, 1);
    }
    metrics.set_da_receipt_cursor(u32::MAX, 1, 1);
    assert_eq!(
        metrics.da_receipt_cursor_status().len(),
        MAX_ACTIVE_EXECUTION_LANES
    );
    assert!(
        metrics
            .da_receipt_cursor_status()
            .iter()
            .all(|cursor| cursor.lane_id != u32::MAX)
    );

    metrics.prune_da_receipt_lanes([7]);
    assert!(
        metrics
            .da_receipt_cursor_status()
            .iter()
            .all(|cursor| cursor.lane_id != 7)
    );
    let dump = metrics.try_to_string().expect("metrics should encode");
    assert!(
        !dump
            .lines()
            .any(|line| { line.starts_with("torii_da_receipt") && line.contains("lane=\"7\"") }),
        "retired-lane receipt series must be removed"
    );

    let lanes = Arc::clone(&metrics.da_receipt_metric_lanes);
    let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = lanes.write().expect("lock should initially be healthy");
        panic!("poison DA receipt metric state");
    }));
    assert!(poisoned.is_err());
    metrics.set_da_receipt_cursor(7, 2, 3);
    assert!(
        metrics
            .da_receipt_cursor_status()
            .iter()
            .any(|cursor| cursor.lane_id == 7 && cursor.epoch == 2 && cursor.highest_sequence == 3),
        "metrics must recover the poisoned cache instead of panicking"
    );
}

#[test]
fn status_strip_nexus_clears_lane_fields() {
    let mut status = Status {
        teu_lane_commit: vec![sample_lane_teu_status()],
        teu_dataspace_backlog: vec![sample_dataspace_teu_status()],
        dataspace_catalog: vec![NexusDataspaceCatalogStatus {
            lane_id: 0,
            lane_alias: "lane-x".into(),
            dataspace_id: 0,
            alias: "universal".into(),
            visibility: "public".into(),
            storage_profile: "full_replica".into(),
            manifest_required: false,
            manifest_ready: true,
            sealed: false,
            manifest_path: None,
            protected_namespaces: Vec::new(),
        }],
        da_receipt_cursors: vec![DaReceiptCursorStatus {
            lane_id: 0,
            epoch: 1,
            highest_sequence: 2,
        }],
        sumeragi: Some(SumeragiConsensusStatus {
            lane_governance_sealed_total: 1,
            lane_governance_sealed_aliases: vec!["lane-x".into()],
            ..SumeragiConsensusStatus::default()
        }),
        ..Status::default()
    };

    status.strip_nexus();

    assert!(status.teu_lane_commit.is_empty());
    assert!(status.teu_dataspace_backlog.is_empty());
    assert!(status.dataspace_catalog.is_empty());
    assert!(status.da_receipt_cursors.is_empty());
    let consensus = status.sumeragi.expect("consensus present");
    assert_eq!(consensus.lane_governance_sealed_total, 0);
    assert!(consensus.lane_governance_sealed_aliases.is_empty());
}

#[cfg(not(feature = "otel-exporter"))]
#[test]
fn sorafs_node_otel_new_and_record_sample_do_not_panic_without_exporter() {
    let otel = SorafsNodeOtel::new();
    otel.record_micropayment_sample(
        "provider",
        MicropaymentCreditSnapshot {
            deterministic_charge: 10_u64.into(),
            credit_generated: 5_u64.into(),
            credit_applied: 4_u64.into(),
            credit_carry: 1_u64.into(),
            outstanding: 2_u64.into(),
        },
        MicropaymentTicketCounters {
            processed: 3,
            won: 1,
            duplicate: 0,
        },
    );
}

#[test]
fn micropayment_credit_snapshot_norito_roundtrip_preserves_exact_quantities() {
    let snapshot = MicropaymentCreditSnapshot {
        deterministic_charge: "0.0000000001".parse().expect("canonical sub-nano quantity"),
        credit_generated: "340282366920938463463374607431768211456"
            .parse()
            .expect("canonical quantity wider than u128"),
        credit_applied: "1.25".parse().expect("canonical fractional quantity"),
        credit_carry: 0_u64.into(),
        outstanding: "0.000000000000000001"
            .parse()
            .expect("canonical exact quantity"),
    };

    let bytes = to_bytes(&snapshot).expect("encode exact micropayment snapshot");
    let archived = from_bytes::<MicropaymentCreditSnapshot>(&bytes)
        .expect("archive exact micropayment snapshot");
    let decoded = MicropaymentCreditSnapshot::deserialize(archived);

    assert_eq!(decoded, snapshot);
}

#[cfg(not(feature = "otel-exporter"))]
#[test]
fn sorafs_reconciliation_otel_new_and_record_do_not_panic_without_exporter() {
    let otel = SorafsReconciliationOtel::new();
    otel.record_run("success");
    otel.record_divergence(2);
}

#[test]
fn records_fastpq_execution_mode_metrics() {
    let metrics = Metrics::default();
    metrics.record_fastpq_execution_mode("auto", "cpu", "none", "apple-m4", "m4", "integrated");
    let value = labeled_metric_value!(
        metrics.fastpq_execution_mode_total,
        &["auto", "cpu", "none", "apple-m4", "m4", "integrated"]
    );
    assert_eq!(value, 1, "FASTPQ execution mode counter increments");
}

#[test]
fn records_fastpq_gpu_disable_and_parity_metrics() {
    let metrics = Metrics::default();
    metrics.inc_fastpq_gpu_disable(
        "poseidon_merkle_pairs",
        "cpu_parity_mismatch",
        "apple-m4",
        "m4",
        "integrated",
    );
    metrics.inc_fastpq_gpu_parity_failure(
        "poseidon_merkle_pairs",
        "cpu_parity_mismatch",
        "apple-m4",
        "m4",
        "integrated",
    );
    assert_labeled_metric_eq!(
        metrics.fastpq_gpu_disable_total,
        &[
            "poseidon_merkle_pairs",
            "cpu_parity_mismatch",
            "apple-m4",
            "m4",
            "integrated",
        ],
        1
    );
    assert_labeled_metric_eq!(
        metrics.fastpq_gpu_parity_failure_total,
        &[
            "poseidon_merkle_pairs",
            "cpu_parity_mismatch",
            "apple-m4",
            "m4",
            "integrated",
        ],
        1
    );
}

#[test]
fn records_fastpq_proof_sidecar_metrics() {
    let metrics = Metrics::default();
    metrics.set_fastpq_proof_sidecar_queue_depth(7);
    metrics.inc_fastpq_proof_sidecar_event("enqueued");
    assert_eq!(metrics.fastpq_proof_sidecar_queue_depth.get(), 7);
    assert_labeled_metric_eq!(metrics.fastpq_proof_sidecar_events_total, &["enqueued"], 1);
}

#[test]
fn records_fastpq_metal_queue_metrics() {
    let metrics = Metrics::default();
    let lanes = [
        FastpqMetalQueueLaneSample {
            index: 0,
            dispatch_count: 10,
            max_in_flight: 2,
            busy_ms: 25.0,
            overlap_ms: 5.0,
        },
        FastpqMetalQueueLaneSample {
            index: 1,
            dispatch_count: 5,
            max_in_flight: 1,
            busy_ms: 10.0,
            overlap_ms: 2.0,
        },
    ];
    let sample = FastpqMetalQueueSample {
        limit: 4,
        max_in_flight: 3,
        dispatch_count: 20,
        window_ms: 50.0,
        busy_ms: 30.0,
        overlap_ms: 12.5,
        lanes: &lanes,
    };
    metrics.record_fastpq_metal_queue_stats("apple-m4", "m4", "integrated", &sample);

    let depth_limit = labeled_metric_value!(
        metrics.fastpq_metal_queue_depth,
        &["apple-m4", "m4", "integrated", "limit"]
    );
    assert!(
        (depth_limit - 4.0).abs() < f64::EPSILON,
        "depth limit recorded"
    );
    let window_seconds = labeled_metric_value!(
        metrics.fastpq_metal_queue_depth,
        &["apple-m4", "m4", "integrated", "window_seconds"]
    );
    assert!(
        (window_seconds - 0.05).abs() < f64::EPSILON,
        "window seconds recorded"
    );
    let busy_ratio = labeled_metric_value!(
        metrics.fastpq_metal_queue_ratio,
        &["apple-m4", "m4", "integrated", "global", "busy"]
    );
    assert!(
        (busy_ratio - 0.6).abs() < 1e-9,
        "global busy ratio derived from sample"
    );
    let lane_busy_ratio = labeled_metric_value!(
        metrics.fastpq_metal_queue_ratio,
        &["apple-m4", "m4", "integrated", "lane-0", "busy"]
    );
    assert!(
        (lane_busy_ratio - 0.5).abs() < 1e-9,
        "lane duty cycle recorded"
    );
}

#[test]
fn records_fastpq_zero_fill_metrics() {
    let metrics = Metrics::default();
    metrics.record_fastpq_zero_fill("apple-m4", "m4", "integrated", 0.25, 32_000);

    let duration = labeled_metric_value!(
        metrics.fastpq_zero_fill_duration_ms,
        &["apple-m4", "m4", "integrated"]
    );
    assert!((duration - 0.25).abs() < f64::EPSILON);
    let bandwidth = labeled_metric_value!(
        metrics.fastpq_zero_fill_bandwidth_gbps,
        &["apple-m4", "m4", "integrated"]
    );
    // (32_000 bytes * 8 bits) / (0.25 ms * 1e6) = 1.024 Gbps
    assert!((bandwidth - 1.024).abs() < 1e-6);
}

#[test]
fn scheduler_layer_width_buckets_norito_json_roundtrip() {
    let values = [1, 2, 3, 4, 5, 6, 7, 8];
    let buckets = SchedulerLayerWidthBuckets::from(values);
    assert_eq!(buckets.as_slice(), &values);

    let bytes = to_bytes(&buckets).expect("serialize buckets");
    let archived =
        from_bytes::<SchedulerLayerWidthBuckets>(&bytes).expect("archived buckets payload");
    let decoded = norito::core::NoritoDeserialize::deserialize(archived);
    assert_eq!(decoded.as_slice(), &values);

    let json_bytes = norito::json::to_vec(&buckets).expect("JSON encode buckets");
    let parsed: SchedulerLayerWidthBuckets =
        norito::json::from_slice(&json_bytes).expect("JSON decode buckets");
    assert_eq!(parsed.as_slice(), &values);
    let json_repr = String::from_utf8(json_bytes).expect("utf8 json encoding");
    assert!(
        json_repr.contains('[') && json_repr.contains(']'),
        "unexpected JSON payload: {json_repr}"
    );
}

#[test]
fn scheduler_layer_width_buckets_from_slice_pads_and_truncates() {
    let input = [42_u64, 7, 9];
    let buckets = SchedulerLayerWidthBuckets::from_slice(&input);
    let mut expected = [0_u64; 8];
    expected[..input.len()].copy_from_slice(&input);
    assert_eq!(buckets.as_slice(), &expected);

    let long_input = [11_u64; 16];
    let truncated = SchedulerLayerWidthBuckets::from_slice(&long_input);
    assert!(truncated.as_slice().iter().all(|&value| value == 11));
}

#[test]
fn taikai_ingest_snapshot_tracks_latest_values() {
    let metrics = Metrics::default();
    metrics.observe_taikai_ingest_latency("cluster-a", "stream-main", 150);
    metrics.observe_taikai_live_edge_drift("cluster-a", "stream-main", -37);
    metrics.inc_taikai_ingest_error("cluster-a", "stream-main", "decode");

    let snapshots = metrics.taikai_ingest_status();
    assert_eq!(snapshots.len(), 1);
    let snapshot = &snapshots[0];
    assert_eq!(snapshot.cluster, "cluster-a");
    assert_eq!(snapshot.stream, "stream-main");
    assert_eq!(snapshot.last_latency_ms, Some(150));
    assert_eq!(snapshot.last_live_edge_drift_ms, Some(-37));
    assert_eq!(snapshot.error_counts.len(), 1);
    assert_eq!(snapshot.error_counts[0].reason, "decode");
    assert_eq!(snapshot.error_counts[0].total, 1);
}

#[test]
fn taikai_ingest_snapshot_prunes_oldest_streams() {
    let metrics = Metrics::default();
    for idx in 0..=TAIKAI_INGEST_SNAPSHOT_CAP {
        let stream = format!("stream-{idx}");
        metrics.observe_taikai_ingest_latency("cluster-a", &stream, 10);
    }

    let snapshots = metrics.taikai_ingest_status();
    assert!(
        snapshots.len() <= TAIKAI_INGEST_SNAPSHOT_CAP,
        "expected snapshots to be bounded, found {} entries",
        snapshots.len()
    );
    let newest = format!("stream-{TAIKAI_INGEST_SNAPSHOT_CAP}");
    assert!(
        snapshots.iter().any(|snapshot| snapshot.stream == newest),
        "most recent stream should be retained"
    );
    assert!(
        snapshots
            .iter()
            .all(|snapshot| snapshot.stream != "stream-0"),
        "oldest stream should be evicted"
    );
}

#[test]
fn taikai_ingest_error_reasons_are_capped() {
    let metrics = Metrics::default();
    for idx in 0..=TAIKAI_INGEST_ERROR_REASON_CAP {
        metrics.inc_taikai_ingest_error("cluster-a", "stream-main", &format!("reason-{idx}"));
    }
    metrics.inc_taikai_ingest_error("cluster-a", "stream-main", "reason-new");

    let snapshots = metrics.taikai_ingest_status();
    let snapshot = snapshots
        .iter()
        .find(|entry| entry.stream == "stream-main")
        .expect("stream-main present");
    assert!(
        snapshot.error_counts.len() <= TAIKAI_INGEST_ERROR_REASON_CAP,
        "expected error reasons to be capped"
    );
    assert!(
        snapshot
            .error_counts
            .iter()
            .any(|entry| entry.reason == "reason-new"),
        "newest reason should be inserted after eviction"
    );
    assert!(
        snapshot
            .error_counts
            .iter()
            .all(|entry| entry.reason != "reason-0"),
        "oldest reason should be evicted to enforce the cap"
    );
}

#[test]
fn taikai_ingest_drift_gauge_preserves_sign() {
    let metrics = Metrics::default();
    metrics.observe_taikai_live_edge_drift("cluster-a", "stream-main", -42);

    let dump = metrics.try_to_string().expect("metrics text");
    let line = find_metric_line(
        &dump,
        "taikai_ingest_live_edge_drift_signed_ms{cluster=\"cluster-a\"",
    );
    let value = parse_metric_value(line);
    assert!(
        (value + 42.0).abs() < 1e-6,
        "expected signed drift gauge to retain negative value, got {value}"
    );
}

#[test]
fn metrics_export_strips_lane_labels_when_nexus_disabled() {
    let metrics = Metrics::default();
    metrics.set_lane_block_height("lane-0", "global", 7);
    metrics.txs.with_label_values(&["committed"]).inc();

    let enabled = metrics
        .try_to_string_with_nexus_gate(true)
        .expect("metrics text");
    assert!(
        enabled.contains("nexus_lane_block_height"),
        "lane metrics should be present when Nexus is enabled"
    );

    let filtered = metrics
        .try_to_string_with_nexus_gate(false)
        .expect("filtered metrics");
    assert!(
        !filtered.contains("nexus_lane_block_height"),
        "lane metrics should be stripped when Nexus is disabled: {filtered}"
    );
    assert!(
        filtered.contains("txs{type=\"committed\"}"),
        "non-lane metrics must remain after filtering: {filtered}"
    );
}

#[test]
fn taikai_alias_rotation_snapshot_tracks_latest_manifest() {
    let metrics = Metrics::default();
    metrics.record_taikai_alias_rotation(
        "cluster-a",
        "event-main",
        "stream-main",
        "sora",
        "docs",
        10,
        20,
        "deadbeef",
    );
    metrics.record_taikai_alias_rotation(
        "cluster-a",
        "event-main",
        "stream-main",
        "sora",
        "docs",
        10,
        24,
        "cafebabe",
    );

    let snapshots = metrics.taikai_alias_rotation_status();
    assert_eq!(snapshots.len(), 1);
    let snapshot = &snapshots[0];
    assert_eq!(snapshot.cluster, "cluster-a");
    assert_eq!(snapshot.event, "event-main");
    assert_eq!(snapshot.stream, "stream-main");
    assert_eq!(snapshot.alias_namespace, "sora");
    assert_eq!(snapshot.alias_name, "docs");
    assert_eq!(snapshot.window_start_sequence, 10);
    assert_eq!(snapshot.window_end_sequence, 24);
    assert_eq!(snapshot.manifest_digest_hex, "cafebabe");
    assert_eq!(snapshot.rotations_total, 2);
    assert!(snapshot.last_updated_unix > 0);

    let dump = metrics.try_to_string().expect("metrics text");
    let metric_line = find_metric_line(
        &dump,
        "taikai_trm_alias_rotations_total{alias_name=\"docs\",alias_namespace=\"sora\"",
    );
    assert!(
        metric_line.contains("cluster=\"cluster-a\"")
            && metric_line.contains("event=\"event-main\"")
            && metric_line.contains("stream=\"stream-main\""),
        "metric labels should include cluster/event/stream"
    );
    let observed = parse_metric_value(metric_line);
    assert!(
        (observed - 2.0).abs() < f64::EPSILON,
        "expected counter to reflect total rotations"
    );
}

#[test]
fn duplicate_metric_panic_flag_follows_override() {
    let flag = duplicate_metrics_flag();
    let previous = flag.load(Ordering::Relaxed);

    set_duplicate_metrics_panic(true);
    assert!(duplicate_metrics_should_panic());
    set_duplicate_metrics_panic(false);
    assert!(!duplicate_metrics_should_panic());

    // Restore prior state to avoid leaking configuration between tests.
    flag.store(previous, Ordering::Relaxed);
}

#[test]
fn metrics_default_registers_without_duplicate_metrics() {
    struct DuplicateMetricsGuard(bool);

    impl Drop for DuplicateMetricsGuard {
        fn drop(&mut self) {
            set_duplicate_metrics_panic(self.0);
        }
    }

    let flag = duplicate_metrics_flag();
    let previous = flag.load(Ordering::Relaxed);
    set_duplicate_metrics_panic(true);
    let _guard = DuplicateMetricsGuard(previous);

    let _metrics = Metrics::default();
}
