#[test]
#[cfg(feature = "telemetry")]
fn audit_outcome_event_includes_expected_fields() {
    use norito::json::to_string as to_json_string;
    let metrics = Arc::new(Metrics::default());
    let telemetry = Telemetry::new(metrics, true);
    let outcome = TelemetryAuditOutcome {
        trace_id: "TRACE-TEST".to_string(),
        slot_height: 42,
        reviewer: "qa-veracity".to_string(),
        status: "fail".to_string(),
        mitigation_url: Some("https://example.net/mitigation".to_string()),
    };

    let payload = telemetry
        .record_audit_outcome(&outcome)
        .expect("telemetry enabled");
    let serialized = to_json_string(&payload).expect("serialize audit event");
    assert!(
        serialized.contains("\"trace_id\":\"TRACE-TEST\""),
        "audit event should include trace identifier"
    );
    assert!(
        serialized.contains("\"status\":\"fail\""),
        "audit event should include status label"
    );
    assert!(
        serialized.contains("mitigation"),
        "audit event should propagate mitigation link"
    );
    assert_eq!(
        telemetry
            .metrics
            .nexus_audit_outcome_total
            .with_label_values(&["TRACE-TEST", "fail"])
            .get(),
        1
    );
    assert!(
        telemetry
            .metrics
            .nexus_audit_outcome_last_timestamp
            .with_label_values(&["TRACE-TEST"])
            .get()
            > 0
    );
}

#[cfg(feature = "telemetry")]
fn record_encode_metrics(telemetry: &StreamingTelemetry, metrics: &Metrics) {
    let encode_stats = TelemetryEncodeStats {
        segment: 7,
        avg_latency_ms: 18,
        dropped_layers: 3,
        avg_audio_jitter_ms: 5,
        max_audio_jitter_ms: 9,
    };
    telemetry.record_encode_stats(&encode_stats);
    assert_eq!(
        metrics.streaming_encode_dropped_layers_total.get(),
        u64::from(encode_stats.dropped_layers)
    );
    assert_eq!(metrics.streaming_encode_latency_ms.get_sample_count(), 1);
    assert_eq!(
        metrics.streaming_encode_audio_jitter_ms.get_sample_count(),
        1
    );
    assert_eq!(
        metrics.streaming_encode_audio_max_jitter_ms.get(),
        u64::from(encode_stats.max_audio_jitter_ms)
    );
}

#[cfg(feature = "telemetry")]
fn record_decode_metrics(telemetry: &StreamingTelemetry, metrics: &Metrics) {
    let decode_stats = TelemetryDecodeStats {
        segment: 7,
        buffer_ms: 120,
        dropped_frames: 2,
        max_decode_queue_ms: 240,
        avg_av_drift_ms: -3,
        max_av_drift_ms: 11,
    };
    telemetry.record_decode_stats(&decode_stats);
    assert_eq!(
        metrics.streaming_decode_dropped_frames_total.get(),
        u64::from(decode_stats.dropped_frames)
    );
    assert_eq!(metrics.streaming_decode_buffer_ms.get_sample_count(), 1);
    assert_eq!(metrics.streaming_decode_max_queue_ms.get_sample_count(), 1);
    assert_eq!(metrics.streaming_decode_av_drift_ms.get_sample_count(), 1);
    assert_eq!(
        metrics.streaming_decode_max_drift_ms.get(),
        u64::from(decode_stats.max_av_drift_ms)
    );
}

#[cfg(feature = "telemetry")]
fn record_network_metrics(telemetry: &StreamingTelemetry, metrics: &Metrics) {
    let network_stats = TelemetryNetworkStats {
        rtt_ms: 33,
        loss_percent_x100: 125,
        fec_repairs: 4,
        fec_failures: 1,
        datagram_reinjects: 6,
    };
    telemetry.record_network_stats(&network_stats);
    assert_eq!(
        metrics.streaming_network_fec_repairs_total.get(),
        u64::from(network_stats.fec_repairs)
    );
    assert_eq!(
        metrics.streaming_network_fec_failures_total.get(),
        u64::from(network_stats.fec_failures)
    );
    assert_eq!(
        metrics.streaming_network_datagram_reinjects_total.get(),
        u64::from(network_stats.datagram_reinjects)
    );
}

#[cfg(feature = "telemetry")]
fn record_sync_metrics(telemetry: &StreamingTelemetry, metrics: &Metrics) {
    let sync_diagnostics = SyncDiagnostics {
        window_ms: 500,
        samples: 96,
        avg_audio_jitter_ms: 6,
        max_audio_jitter_ms: 12,
        avg_av_drift_ms: -4,
        max_av_drift_ms: 15,
        ewma_av_drift_ms: -2,
        violation_count: 3,
    };
    telemetry.record_sync_diagnostics(&sync_diagnostics);
    assert_eq!(metrics.streaming_audio_jitter_ms.get_sample_count(), 1);
    assert_eq!(
        metrics.streaming_audio_max_jitter_ms.get(),
        u64::from(sync_diagnostics.max_audio_jitter_ms)
    );
    assert_eq!(metrics.streaming_av_drift_ms.get_sample_count(), 1);
    assert_eq!(
        metrics.streaming_av_max_drift_ms.get(),
        u64::from(sync_diagnostics.max_av_drift_ms)
    );
    assert_eq!(
        metrics.streaming_av_drift_ewma_ms.get(),
        i64::from(sync_diagnostics.ewma_av_drift_ms)
    );
    assert_eq!(
        metrics.streaming_av_sync_window_ms.get(),
        u64::from(sync_diagnostics.window_ms)
    );
    assert_eq!(
        metrics.streaming_av_sync_violation_total.get(),
        u64::from(sync_diagnostics.violation_count)
    );
    assert_eq!(metrics.streaming_network_rtt_ms.get_sample_count(), 1);
}

#[cfg(feature = "telemetry")]
fn record_energy_metrics(telemetry: &StreamingTelemetry, metrics: &Metrics) {
    let energy_stats = TelemetryEnergyStats {
        segment: 7,
        encoder_milliwatts: 950,
        decoder_milliwatts: 870,
    };
    telemetry.record_energy_stats(&energy_stats);
    assert_eq!(metrics.streaming_energy_encoder_mw.get_sample_count(), 1);
    assert_eq!(metrics.streaming_energy_decoder_mw.get_sample_count(), 1);
}

#[test]
#[cfg(feature = "telemetry")]
fn streaming_telemetry_records_metrics() {
    let metrics = Arc::new(Metrics::default());
    let telemetry = StreamingTelemetry::new(metrics.clone(), true);
    let metrics_ref: &Metrics = &metrics;

    record_encode_metrics(&telemetry, metrics_ref);
    record_decode_metrics(&telemetry, metrics_ref);
    record_network_metrics(&telemetry, metrics_ref);
    record_sync_metrics(&telemetry, metrics_ref);
    record_energy_metrics(&telemetry, metrics_ref);

    telemetry.record_storage_budget_usage("soranet_spool", 64, 128);
    telemetry.inc_storage_budget_exceeded("soranet_spool");
    telemetry.inc_soranet_provision_failure();
    telemetry.inc_soranet_provision_queue_drop("full");
    telemetry.inc_soranet_provision_queue_drop("disconnected");
    assert_eq!(
        metrics
            .storage_budget_bytes_used
            .with_label_values(&["soranet_spool"])
            .get(),
        64
    );
    assert_eq!(
        metrics
            .storage_budget_bytes_limit
            .with_label_values(&["soranet_spool"])
            .get(),
        128
    );
    assert_eq!(
        metrics
            .storage_budget_exceeded_total
            .with_label_values(&["soranet_spool"])
            .get(),
        1
    );
    assert_eq!(metrics.streaming_soranet_provision_fail_total.get(), 1);
    assert_eq!(
        metrics
            .streaming_soranet_provision_queue_drop_total
            .with_label_values(&["full"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .streaming_soranet_provision_queue_drop_total
            .with_label_values(&["disconnected"])
            .get(),
        1
    );
}

#[test]
#[cfg(feature = "telemetry")]
fn streaming_telemetry_debug_includes_counters() {
    let metrics = Arc::new(Metrics::default());
    let telemetry = StreamingTelemetry::new(metrics, true);
    let rendered = format!("{telemetry:?}");
    assert!(rendered.contains("StreamingTelemetry"));
    assert!(rendered.contains("rekeys_total"));
    assert!(rendered.contains("gck_rotations_total"));
}

#[test]
fn state_telemetry_detached_counters_set() {
    let (metrics, st) = test_state_telemetry(true);
    st.set_pipeline_detached_prepared(LaneId::SINGLE, 3);
    st.set_pipeline_detached_merged(LaneId::SINGLE, 2);
    st.set_pipeline_detached_fallback(LaneId::SINGLE, 1);
    st.set_pipeline_detached_fallback_reason(LaneId::SINGLE, "fee_postprocessing", 1);
    assert_eq!(metrics.pipeline_detached_prepared.get(), 3);
    assert_eq!(metrics.pipeline_detached_merged.get(), 2);
    assert_eq!(metrics.pipeline_detached_fallback.get(), 1);
    assert_eq!(
        metrics
            .pipeline_detached_fallback_reason
            .with_label_values(&["fee_postprocessing"])
            .get(),
        1
    );
}

#[test]
fn state_telemetry_pipeline_dag_emits_without_nexus() {
    let (metrics, st) = test_state_telemetry(true);
    st.set_nexus_enabled(false);

    st.set_pipeline_dag(LaneId::SINGLE, 7, 3);

    assert_eq!(metrics.pipeline_dag_vertices.get(), 7);
    assert_eq!(metrics.pipeline_dag_edges.get(), 3);
}

#[test]
fn state_telemetry_pipeline_access_sources_and_conflict_rate_set() {
    let (metrics, st) = test_state_telemetry(true);

    st.inc_pipeline_access_set_source(AccessSetSource::ManifestHints, 2);
    st.inc_pipeline_access_set_source(AccessSetSource::PrepassMerge, 1);
    st.set_pipeline_conflict_rate_bps(LaneId::SINGLE, 250);

    assert_eq!(
        metrics
            .pipeline_access_set_source_total
            .with_label_values(&["manifest_hints"])
            .get(),
        2
    );
    assert_eq!(
        metrics
            .pipeline_access_set_source_total
            .with_label_values(&["prepass_merge"])
            .get(),
        1
    );
    assert_eq!(metrics.pipeline_conflict_rate_bps.get(), 250);
}

#[test]
fn consensus_message_counters_update() {
    let (metrics, telemetry) = test_telemetry(true);

    let vote_hash = HashOf::<iroha_data_model::block::Header>::from_untyped_unchecked(
        Hash::prehashed([0x11; Hash::LENGTH]),
    );
    let vote = consensus::Vote {
        phase: consensus::Phase::Prepare,
        block_hash: vote_hash,
        parent_state_root: iroha_crypto::Hash::prehashed([0u8; iroha_crypto::Hash::LENGTH]),
        post_state_root: iroha_crypto::Hash::prehashed([0u8; iroha_crypto::Hash::LENGTH]),
        height: 1,
        view: 1,
        epoch: 0,
        chain_order_hash: crate::sumeragi::consensus::default_chain_order_hash(),
        rechain_seq: 0,
        highest_qc: None,
        signer: 0,
        bls_sig: Vec::new(),
    };
    let vote_msg = BlockMessage::QcVote(vote.clone());
    telemetry.note_consensus_message_sent(&vote_msg);
    telemetry.note_consensus_message_received(&vote_msg);

    assert_eq!(
        metrics
            .sumeragi_votes_sent_total
            .with_label_values(&[super::PHASE_PREPARE])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_votes_received_total
            .with_label_values(&[super::PHASE_PREPARE])
            .get(),
        1
    );

    let qc_hash = HashOf::<iroha_data_model::block::Header>::from_untyped_unchecked(
        Hash::prehashed([0x22; Hash::LENGTH]),
    );
    let validator_set = vec![checked_peer_id()];
    let qc = consensus::Qc {
        phase: consensus::Phase::Commit,
        subject_block_hash: qc_hash,
        parent_state_root: iroha_crypto::Hash::prehashed([0u8; iroha_crypto::Hash::LENGTH]),
        post_state_root: iroha_crypto::Hash::prehashed([0u8; iroha_crypto::Hash::LENGTH]),
        height: 2,
        view: 3,
        epoch: 0,
        chain_order_hash: crate::sumeragi::consensus::default_chain_order_hash(),
        rechain_seq: 0,
        mode_tag: consensus::PERMISSIONED_TAG.to_string(),
        highest_qc: None,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set,
        aggregate: consensus::QcAggregate {
            signers_bitmap: vec![0x01],
            bls_aggregate_signature: Vec::new(),
        },
    };
    let qc_msg = BlockMessage::Qc(qc.clone());
    telemetry.note_consensus_message_sent(&qc_msg);
    telemetry.note_consensus_message_received(&qc_msg);

    assert_eq!(
        metrics
            .sumeragi_qc_sent_total
            .with_label_values(&[super::PHASE_COMMIT])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_qc_received_total
            .with_label_values(&[super::PHASE_COMMIT])
            .get(),
        1
    );
}

#[test]
fn nexus_teu_metrics_recorded() {
    let (metrics, telemetry) = test_state_telemetry(true);

    let lane_update = LaneTeuGaugeUpdate {
        capacity: 128,
        committed: 64,
        buckets: NexusLaneTeuBuckets {
            floor: 32,
            headroom: 32,
            must_serve: 0,
            circuit_breaker: 0,
        },
        trigger_level: 1,
        starvation_bound_slots: 42,
    };
    telemetry.record_nexus_scheduler_lane_teu(LaneId::SINGLE, lane_update);
    telemetry.inc_nexus_scheduler_lane_teu_deferral(LaneId::SINGLE, "cap_exceeded", 3);
    telemetry.inc_nexus_scheduler_must_serve_truncations(LaneId::SINGLE, 2);
    telemetry.record_nexus_scheduler_dataspace_teu(
        LaneId::SINGLE,
        DataSpaceId::UNIVERSAL,
        DataspaceTeuGaugeUpdate {
            backlog: 5,
            age_slots: 3,
            virtual_finish: 7,
        },
    );

    let lane_label = LaneId::SINGLE.as_u32().to_string();
    assert_eq!(
        metrics
            .nexus_scheduler_lane_teu_capacity
            .with_label_values(&[lane_label.as_str()])
            .get(),
        128
    );
    assert_eq!(
        metrics
            .nexus_scheduler_lane_trigger_level
            .with_label_values(&[lane_label.as_str()])
            .get(),
        1
    );
    for (bucket, value) in lane_update.buckets.iter() {
        assert_eq!(
            metrics
                .nexus_scheduler_lane_teu_slot_breakdown
                .with_label_values(&[lane_label.as_str(), bucket])
                .get(),
            value
        );
    }
    assert_eq!(
        metrics
            .nexus_scheduler_lane_teu_deferral_total
            .with_label_values(&[lane_label.as_str(), "cap_exceeded"])
            .get(),
        3
    );
    assert_eq!(
        metrics
            .nexus_scheduler_must_serve_truncations_total
            .with_label_values(&[lane_label.as_str()])
            .get(),
        2
    );

    let lane_snapshots = metrics
        .nexus_scheduler_lane_teu_status
        .read()
        .expect("lane TEU cache poisoned");
    let snapshot = lane_snapshots
        .get(&LaneId::SINGLE.as_u32())
        .expect("lane snapshot missing");
    assert_eq!(snapshot.capacity, lane_update.capacity);
    assert_eq!(snapshot.committed, lane_update.committed);
    assert_eq!(snapshot.deferrals.cap_exceeded, 3);
    assert_eq!(snapshot.must_serve_truncations, 2);

    let ds_label = DataSpaceId::UNIVERSAL.as_u64().to_string();
    assert_eq!(
        metrics
            .nexus_scheduler_dataspace_teu_backlog
            .with_label_values(&[lane_label.as_str(), ds_label.as_str()])
            .get(),
        5
    );
    let ds_snapshots = metrics
        .nexus_scheduler_dataspace_teu_status
        .read()
        .expect("dataspace TEU cache poisoned");
    let ds_snapshot = ds_snapshots
        .get(&(LaneId::SINGLE.as_u32(), DataSpaceId::UNIVERSAL.as_u64()))
        .expect("dataspace snapshot missing");
    assert_eq!(ds_snapshot.backlog, 5);
    assert_eq!(ds_snapshot.age_slots, 3);
    assert_eq!(ds_snapshot.virtual_finish, 7);
}

#[test]
fn dataspace_pipeline_summary_accumulates_tx_served_lifetime() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let lane_id = LaneId::SINGLE;
    let dataspace_id = DataSpaceId::UNIVERSAL;

    telemetry.record_dataspace_pipeline_summary(
        lane_id,
        dataspace_id,
        DataspacePipelineSummary { tx_served: 2 },
    );
    telemetry.record_dataspace_pipeline_summary(
        lane_id,
        dataspace_id,
        DataspacePipelineSummary { tx_served: 3 },
    );

    let ds_snapshots = metrics
        .nexus_scheduler_dataspace_teu_status
        .read()
        .expect("dataspace TEU cache poisoned");
    let ds_snapshot = ds_snapshots
        .get(&(lane_id.as_u32(), dataspace_id.as_u64()))
        .expect("dataspace snapshot missing");
    assert_eq!(ds_snapshot.tx_served, 5);
}

#[test]
fn nexus_lane_metrics_skipped_when_disabled() {
    let (metrics, telemetry) = test_state_telemetry(true);
    telemetry.set_nexus_enabled(false);

    telemetry.record_nexus_scheduler_lane_teu(
        LaneId::SINGLE,
        LaneTeuGaugeUpdate {
            capacity: 50,
            committed: 25,
            buckets: NexusLaneTeuBuckets {
                floor: 10,
                headroom: 40,
                must_serve: 0,
                circuit_breaker: 0,
            },
            trigger_level: 1,
            starvation_bound_slots: 4,
        },
    );
    telemetry.inc_nexus_scheduler_lane_teu_deferral(LaneId::SINGLE, "cap_exceeded", 2);
    telemetry.record_nexus_scheduler_dataspace_teu(
        LaneId::SINGLE,
        DataSpaceId::UNIVERSAL,
        DataspaceTeuGaugeUpdate {
            backlog: 9,
            age_slots: 3,
            virtual_finish: 11,
        },
    );
    telemetry.set_pipeline_layer_count(LaneId::SINGLE, 7);

    let lane_label = LaneId::SINGLE.as_u32().to_string();
    let ds_label = DataSpaceId::UNIVERSAL.as_u64().to_string();
    assert_eq!(
        metrics
            .nexus_scheduler_lane_teu_capacity
            .with_label_values(&[lane_label.as_str()])
            .get(),
        0
    );
    assert_eq!(
        metrics
            .nexus_scheduler_lane_teu_deferral_total
            .with_label_values(&[lane_label.as_str(), "cap_exceeded"])
            .get(),
        0
    );
    assert_eq!(
        metrics
            .nexus_scheduler_dataspace_teu_backlog
            .with_label_values(&[lane_label.as_str(), ds_label.as_str()])
            .get(),
        0
    );
    assert_eq!(metrics.pipeline_layer_count.get(), 0);
}

#[test]
fn sumeragi_new_view_counters_and_highest_qc_gauge() {
    let (metrics, tel) = test_telemetry(true);

    // Ensure initial values are zero
    assert_eq!(metrics.sumeragi_new_view_publish_total.get(), 0);
    assert_eq!(metrics.sumeragi_new_view_recv_total.get(), 0);
    assert_eq!(metrics.sumeragi_highest_qc_height.get(), 0);

    // Increment publish twice and receive three times
    tel.inc_new_view_publish();
    tel.inc_new_view_publish();
    tel.inc_new_view_recv();
    tel.inc_new_view_recv();
    tel.inc_new_view_recv();

    assert_eq!(metrics.sumeragi_new_view_publish_total.get(), 2);
    assert_eq!(metrics.sumeragi_new_view_recv_total.get(), 3);

    // Record per-(height,view) receipt count
    tel.set_new_view_receipts(7, 3, 5);
    assert_eq!(
        metrics
            .sumeragi_new_view_receipts_by_hv
            .with_label_values(&["7", "3"])
            .get(),
        5
    );

    // Set highest QC height
    tel.set_highest_qc_height(64);
    assert_eq!(metrics.sumeragi_highest_qc_height.get(), 64);
}

#[cfg(feature = "telemetry")]
#[test]
fn queue_backpressure_metrics_updated() {
    let (metrics, telemetry) = test_state_telemetry(true);

    record_state_tx_queue_backpressure(&telemetry, 12, 64, 1_024, 2_048, false, false, false, 500);
    assert_eq!(metrics.sumeragi_tx_queue_depth.get(), 12);
    assert_eq!(metrics.sumeragi_tx_queue_capacity.get(), 64);
    assert_eq!(metrics.sumeragi_tx_queue_retained_bytes.get(), 1_024);
    assert_eq!(metrics.sumeragi_tx_queue_max_retained_bytes.get(), 2_048);
    assert_eq!(metrics.sumeragi_tx_queue_saturated.get(), 0);
    assert_eq!(metrics.sumeragi_tx_queue_saturated_by_count.get(), 0);
    assert_eq!(metrics.sumeragi_tx_queue_saturated_by_bytes.get(), 0);
    assert_eq!(metrics.sumeragi_tx_queue_saturated_by_age.get(), 0);
    assert_eq!(metrics.sumeragi_tx_queue_oldest_queued_age_ms.get(), 500);

    record_state_tx_queue_backpressure(&telemetry, 63, 64, 2_048, 2_048, false, true, true, 7_500);
    assert_eq!(metrics.sumeragi_tx_queue_depth.get(), 63);
    assert_eq!(metrics.sumeragi_tx_queue_capacity.get(), 64);
    assert_eq!(metrics.sumeragi_tx_queue_retained_bytes.get(), 2_048);
    assert_eq!(metrics.sumeragi_tx_queue_max_retained_bytes.get(), 2_048);
    assert_eq!(metrics.sumeragi_tx_queue_saturated.get(), 1);
    assert_eq!(metrics.sumeragi_tx_queue_saturated_by_count.get(), 0);
    assert_eq!(metrics.sumeragi_tx_queue_saturated_by_bytes.get(), 1);
    assert_eq!(metrics.sumeragi_tx_queue_saturated_by_age.get(), 1);
    assert_eq!(metrics.sumeragi_tx_queue_oldest_queued_age_ms.get(), 7_500);
}

#[cfg(feature = "telemetry")]
#[test]
fn pending_block_metrics_updated() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.record_pending_block_metrics(12, 4, 1);
    assert_eq!(metrics.sumeragi_pending_blocks_total.get(), 12);
    assert_eq!(metrics.sumeragi_pending_blocks_blocking.get(), 4);
    assert_eq!(metrics.sumeragi_commit_inflight_queue_depth.get(), 1);
}

#[cfg(feature = "telemetry")]
#[test]
fn prf_context_updates_metrics() {
    let (metrics, telemetry) = test_telemetry(true);
    let seed = [0xAB; 32];

    telemetry.set_prf_context(Some(seed), 42, 3);
    assert_eq!(metrics.sumeragi_prf_height.get(), 42);
    assert_eq!(metrics.sumeragi_prf_view.get(), 3);
    let stored = metrics
        .sumeragi_prf_epoch_seed_hex
        .read()
        .expect("PRF seed lock poisoned")
        .clone();
    let expected = hex::encode(seed);
    assert_eq!(stored.as_deref(), Some(expected.as_str()));

    telemetry.set_prf_context(None, 0, 0);
    assert_eq!(metrics.sumeragi_prf_height.get(), 0);
    assert_eq!(metrics.sumeragi_prf_view.get(), 0);
    assert!(
        metrics
            .sumeragi_prf_epoch_seed_hex
            .read()
            .expect("PRF seed lock poisoned")
            .is_none()
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn tiered_snapshot_metrics_updated() {
    let (metrics, telemetry) = test_state_telemetry(true);

    record_state_tiered_snapshot(&telemetry, 7, 3, 512, 2, 1024, 1, 2, 3, 2048, 4, 512);
    assert_eq!(metrics.state_tiered_last_snapshot_index.get(), 7);
    assert_eq!(metrics.state_tiered_hot_entries.get(), 3);
    assert_eq!(metrics.state_tiered_hot_bytes.get(), 512);
    assert_eq!(metrics.state_tiered_cold_entries.get(), 2);
    assert_eq!(metrics.state_tiered_cold_bytes.get(), 1024);
    assert_eq!(metrics.state_tiered_hot_promotions.get(), 1);
    assert_eq!(metrics.state_tiered_hot_demotions.get(), 2);
    assert_eq!(metrics.state_tiered_hot_grace_overflow_keys.get(), 3);
    assert_eq!(metrics.state_tiered_hot_grace_overflow_bytes.get(), 2048);
    assert_eq!(metrics.state_tiered_cold_reused_entries.get(), 4);
    assert_eq!(metrics.state_tiered_cold_reused_bytes.get(), 512);
}

#[cfg(feature = "telemetry")]
#[test]
fn storage_budget_metrics_updated() {
    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.record_storage_budget_usage("kura", 512, 2048);
    telemetry.inc_storage_budget_exceeded("kura");

    assert_eq!(
        metrics
            .storage_budget_bytes_used
            .with_label_values(&["kura"])
            .get(),
        512
    );
    assert_eq!(
        metrics
            .storage_budget_bytes_limit
            .with_label_values(&["kura"])
            .get(),
        2048
    );
    assert_eq!(
        metrics
            .storage_budget_exceeded_total
            .with_label_values(&["kura"])
            .get(),
        1
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn storage_da_metrics_updated() {
    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.inc_storage_da_cache("kura", "hit");
    telemetry.inc_storage_da_cache("kura", "miss");
    telemetry.add_storage_da_churn_bytes("kura", "evicted", 1024);
    telemetry.add_storage_da_churn_bytes("kura", "rehydrated", 512);

    assert_eq!(
        metrics
            .storage_da_cache_total
            .with_label_values(&["kura", "hit"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .storage_da_cache_total
            .with_label_values(&["kura", "miss"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .storage_da_churn_bytes_total
            .with_label_values(&["kura", "evicted"])
            .get(),
        1024
    );
    assert_eq!(
        metrics
            .storage_da_churn_bytes_total
            .with_label_values(&["kura", "rehydrated"])
            .get(),
        512
    );
}

#[test]
fn state_telemetry_debug_smoke() {
    let telemetry = StateTelemetry::new(Arc::new(Metrics::default()), true);
    let formatted = format!("{telemetry:?}");
    assert!(formatted.contains("StateTelemetry"));
}

fn governance_proposal_count(metrics: &Metrics, status: &str) -> u64 {
    metrics
        .governance_proposals_status
        .with_label_values(&[status])
        .get()
}

#[cfg(feature = "telemetry")]
#[test]
fn governance_proposal_transition_updates_gauges() {
    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.record_governance_proposal_transition(
        None,
        crate::state::GovernanceProposalStatus::Proposed,
    );
    assert_eq!(governance_proposal_count(&metrics, "proposed"), 1);

    telemetry.record_governance_proposal_transition(
        Some(crate::state::GovernanceProposalStatus::Proposed),
        crate::state::GovernanceProposalStatus::Approved,
    );
    assert_eq!(governance_proposal_count(&metrics, "proposed"), 0);
    assert_eq!(governance_proposal_count(&metrics, "approved"), 1);
}

#[cfg(feature = "telemetry")]
#[test]
fn governance_proposal_gauge_seeding_resets_counts() {
    use crate::state::GovernanceProposalStatus as GPS;

    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.record_governance_proposal_transition(None, GPS::Proposed);
    telemetry.seed_governance_proposal_statuses([GPS::Approved, GPS::Approved, GPS::Rejected]);

    assert_eq!(governance_proposal_count(&metrics, "proposed"), 0);
    assert_eq!(governance_proposal_count(&metrics, "approved"), 2);
    assert_eq!(governance_proposal_count(&metrics, "rejected"), 1);
    assert_eq!(governance_proposal_count(&metrics, "enacted"), 0);
}

#[cfg(feature = "telemetry")]
#[test]
fn governance_events_drive_metrics_via_ingest() {
    use iroha_data_model::events::data::governance::{
        GovernanceEvent, GovernanceProposalApproved, GovernanceProposalEnacted,
    };

    use crate::state::GovernanceProposalStatus as GPS;

    let (metrics, telemetry) = test_state_telemetry(true);
    let proposal_id = [0xAB; 32];

    telemetry.seed_governance_proposals([(proposal_id, GPS::Proposed)]);

    telemetry.ingest_data_event(&DataEvent::Governance(GovernanceEvent::ProposalApproved(
        GovernanceProposalApproved { id: proposal_id },
    )));
    assert_eq!(governance_proposal_count(&metrics, "proposed"), 0);
    assert_eq!(governance_proposal_count(&metrics, "approved"), 1);

    telemetry.ingest_data_event(&DataEvent::Governance(GovernanceEvent::ProposalEnacted(
        GovernanceProposalEnacted { id: proposal_id },
    )));
    assert_eq!(governance_proposal_count(&metrics, "approved"), 0);
    assert_eq!(governance_proposal_count(&metrics, "enacted"), 1);
}

#[cfg(feature = "telemetry")]
#[test]
fn council_persist_event_updates_gauges() {
    use iroha_data_model::{
        events::data::governance::{GovernanceCouncilPersisted, GovernanceEvent},
        isi::governance::CouncilDerivationKind,
    };

    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.on_governance_event(&GovernanceEvent::CouncilPersisted(
        GovernanceCouncilPersisted {
            epoch: 4,
            members_count: 3,
            alternates_count: 1,
            candidates_count: 5,
            derived_by: CouncilDerivationKind::Sortition,
        },
    ));

    assert_eq!(metrics.governance_council_members.get(), 3);
    assert_eq!(metrics.governance_council_alternates.get(), 1);
    assert_eq!(metrics.governance_council_candidates.get(), 5);
    assert_eq!(metrics.governance_council_epoch.get(), 4);
}

#[cfg(feature = "telemetry")]
#[test]
fn governance_bond_events_increment() {
    use iroha_data_model::events::data::governance::{
        GovernanceEvent, GovernanceLockCreated, GovernanceLockExtended, GovernanceLockUnlocked,
    };

    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.ingest_data_event(&DataEvent::Governance(GovernanceEvent::LockCreated(
        GovernanceLockCreated {
            referendum_id: "ref".to_string(),
            owner: iroha_test_samples::ALICE_ID.clone(),
            amount: 10_u64.into(),
            expiry_height: 5,
        },
    )));
    telemetry.ingest_data_event(&DataEvent::Governance(GovernanceEvent::LockExtended(
        GovernanceLockExtended {
            referendum_id: "ref".to_string(),
            owner: iroha_test_samples::ALICE_ID.clone(),
            amount: 12_u64.into(),
            expiry_height: 6,
        },
    )));
    telemetry.ingest_data_event(&DataEvent::Governance(GovernanceEvent::LockUnlocked(
        GovernanceLockUnlocked {
            referendum_id: "ref".to_string(),
            owner: iroha_test_samples::ALICE_ID.clone(),
            amount: 12_u64.into(),
        },
    )));

    assert_eq!(
        metrics
            .governance_bond_events_total
            .with_label_values(&["lock_created"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .governance_bond_events_total
            .with_label_values(&["lock_extended"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .governance_bond_events_total
            .with_label_values(&["lock_unlocked"])
            .get(),
        1
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn citizen_service_events_increment() {
    use iroha_data_model::isi::governance::CitizenServiceEvent;

    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.record_citizen_service_event(CitizenServiceEvent::Decline, &Quantity::zero());
    telemetry
        .record_citizen_service_event(CitizenServiceEvent::Misconduct, &Quantity::from(10_u64));

    assert_eq!(
        metrics
            .governance_citizen_service_events_total
            .with_label_values(&["decline"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .governance_citizen_service_events_total
            .with_label_values(&["misconduct"])
            .get(),
        1
    );
}

#[test]
fn protected_namespace_enforcement_and_manifest_activation_metrics() {
    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.record_protected_namespace_enforcement("allowed");
    telemetry.record_protected_namespace_enforcement("rejected");
    telemetry.record_manifest_quorum_enforcement("satisfied");
    telemetry.record_manifest_quorum_enforcement("rejected");
    assert_eq!(
        metrics
            .governance_protected_namespace_total
            .with_label_values(&["allowed"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .governance_protected_namespace_total
            .with_label_values(&["rejected"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .governance_manifest_quorum_total
            .with_label_values(&["satisfied"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .governance_manifest_quorum_total
            .with_label_values(&["rejected"])
            .get(),
        1
    );

    telemetry.record_manifest_activation(None, "manifest_inserted");
    let activation = GovernanceManifestActivation {
        contract_address: "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
            .to_string(),
        code_hash_hex: "deadbeef".to_string(),
        abi_hash_hex: Some("cafebabe".to_string()),
        height: 9,
        activated_at_ms: 42,
    };
    telemetry.record_manifest_activation(Some(activation.clone()), "instance_bound");
    assert_eq!(
        metrics
            .governance_manifest_activations_total
            .with_label_values(&["manifest_inserted"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .governance_manifest_activations_total
            .with_label_values(&["instance_bound"])
            .get(),
        1
    );
    let recent = metrics
        .governance_manifest_recent
        .read()
        .expect("governance manifest cache lock poisoned");
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].contract_address, activation.contract_address);
}

impl SystemUnderTest {
    fn new() -> Self {
        let metrics = Arc::new(Metrics::default());

        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let (leader_public_key, leader_private_key) =
            checked_keypair_with_algorithm(Algorithm::BlsNormal).into_parts();
        let local_peer_id = PeerId::new(leader_public_key);
        let (account_id, account_keypair) = gen_account_in("wonderland");
        let account = Account::new(account_id.clone()).build(&account_id);
        let world = World::with([], [account], []);
        {
            let mut peers_block = world.peers.block();
            let _ = peers_block.get_mut().push(local_peer_id.clone());
            peers_block.commit();
        }
        let state = Arc::new(State::with_telemetry(
            world,
            kura.clone(),
            query_handle,
            StateTelemetry::new(metrics.clone(), true),
        ));
        let (peers_tx, peers_rx) = watch::channel(<_>::default());
        let (mock_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(
            iroha_config::parameters::actual::Queue {
                capacity: nonzero!(10usize),
                capacity_per_user: nonzero!(10usize),
                transaction_time_to_live: Duration::from_secs(100),
                ..Default::default()
            },
            &time_source,
        ));

        let (telemetry, child) = start(
            metrics,
            state.clone(),
            kura.clone(),
            queue,
            peers_rx,
            local_peer_id.clone(),
            time_source.clone(),
            true,
        );

        let chain_id = state.chain_id.clone();
        let topology = Topology::new(vec![local_peer_id.clone()]);

        Self {
            telemetry,
            _child: child,
            mock_time_handle,
            time_source,
            kura,
            state,
            chain_id,
            online_peers_tx: peers_tx,
            account_id,
            account_keypair,
            topology,
            leader_private_key,
        }
    }

    fn accepted_transaction<I>(
        &self,
        instructions: impl IntoIterator<Item = I>,
    ) -> AcceptedTransaction<'static>
    where
        I: Into<InstructionBox>,
    {
        let (max_clock_drift, tx_limits) = {
            let params = &self.state.view().world.parameters;
            (params.sumeragi().max_clock_drift(), params.transaction())
        };

        let tx = TransactionBuilder::new_with_time_source(
            self.chain_id.clone(),
            self.account_id.clone(),
            &self.time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(instructions)
        .sign(self.account_keypair.private_key());
        let crypto_cfg = self.state.crypto();
        AcceptedTransaction::accept(
            tx,
            &self.chain_id,
            max_clock_drift,
            tx_limits,
            crypto_cfg.as_ref(),
        )
        .unwrap()
    }

    fn build_block(&self, transactions: Vec<AcceptedTransaction<'static>>) -> NewBlock {
        BlockBuilder::new_with_time_source(transactions, self.time_source.clone())
            .chain(0, self.state.view().latest_block().as_deref())
            .sign(&self.leader_private_key)
            .unpack(|_| {})
    }

    fn create_block(&self) -> NewBlock {
        let tx = self.accepted_transaction([Log::new(Level::DEBUG, "meow".to_string())]);
        self.build_block(vec![tx])
    }

    fn commit_block(&self, block: NewBlock) -> CommittedBlock {
        let mut state_block = self.state.block(block.header());
        let block = block
            .validate_and_record_transactions(&mut state_block)
            .unpack(|_| {})
            .commit(&self.topology)
            .unpack(|_| {})
            .unwrap();
        let _events =
            state_block.apply_without_execution(&block, self.topology.as_ref().to_owned());
        state_block.commit().unwrap();

        self.kura
            .store_block(block.clone())
            .expect("store block for telemetry fixture");

        block
    }

    async fn report_commit_block(&self, block_header: &BlockHeader) {
        let handle = self.telemetry.clone();
        let header = *block_header;
        spawn_blocking(move || handle.report_block_commit_blocking(&header))
            .await
            .unwrap();
    }

    async fn force_sync(&self) {
        let _ = self.telemetry.metrics_fresh().await;
    }
}

fn random_peer(addr: SocketAddr) -> Peer {
    Peer::new(addr, checked_keypair().public_key().clone())
}

#[tokio::test]
async fn initial_metrics() {
    let sut = SystemUnderTest::new();

    let metrics = sut.telemetry.metrics().await;

    assert_eq!(metrics.block_height.get(), 0);
    assert_eq!(metrics.last_commit_time_ms.get(), 0);
    assert_eq!(metrics.last_block_committed_at_ms.get(), 0);
    assert_eq!(metrics.last_non_empty_block_committed_at_ms.get(), 0);
    assert_eq!(metrics.domains.get(), 0);
    assert_eq!(metrics.connected_peers.get(), 0);
}

#[tokio::test]
async fn telemetry_disabled_skips_updates() {
    use iroha_primitives::time::TimeSource;
    use tokio::sync::watch;
    // Build minimal components
    let metrics = Arc::new(Metrics::default());
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let (local_pk, _) = checked_keypair_with_algorithm(Algorithm::BlsNormal).into_parts();
    let local_peer_id = PeerId::new(local_pk);
    let world = World::default();
    {
        let mut peers_block = world.peers.block();
        let _ = peers_block.get_mut().push(local_peer_id.clone());
        peers_block.commit();
    }
    let state = Arc::new(State::with_telemetry(
        world,
        kura.clone(),
        query,
        StateTelemetry::new(metrics.clone(), false),
    ));
    let (peers_tx, peers_rx) = watch::channel(<_>::default());
    let (_mh, time_source) = TimeSource::new_mock(Duration::default());
    let queue = Arc::new(Queue::test(
        iroha_config::parameters::actual::Queue {
            capacity: nonzero_ext::nonzero!(10usize),
            capacity_per_user: nonzero_ext::nonzero!(10usize),
            transaction_time_to_live: Duration::from_secs(100),
            ..Default::default()
        },
        &time_source,
    ));

    let (tel, _child) = start(
        metrics.clone(),
        state,
        kura,
        queue,
        peers_rx,
        local_peer_id,
        time_source,
        false, // disabled
    );
    let _ = peers_tx; // keep sender alive

    // Attempt to change metrics via Telemetry API
    tel.inc_dropped_messages();
    tel.set_view_changes(42);
    // Force a sync; actor should no-op when disabled
    let m = tel.metrics().await;
    assert_eq!(m.dropped_messages.get(), 0);
    assert_eq!(m.view_changes.get(), 0);
}

#[test]
fn pacemaker_gauges_setters_update_metrics() {
    let (metrics, tel) = test_telemetry(true);
    tel.set_pacemaker_round_elapsed_ms(111);
    tel.set_pacemaker_view_timeout_target_ms(222);
    tel.set_pacemaker_view_timeout_remaining_ms(33);
    assert_eq!(metrics.sumeragi_pacemaker_round_elapsed_ms.get(), 111);
    assert_eq!(metrics.sumeragi_pacemaker_view_timeout_target_ms.get(), 222);
    assert_eq!(
        metrics.sumeragi_pacemaker_view_timeout_remaining_ms.get(),
        33
    );
}

#[test]
fn pacemaker_backpressure_reason_metrics_update() {
    let (metrics, tel) = test_telemetry(true);
    tel.inc_pacemaker_backpressure_deferral_reason("queue_saturated");
    tel.set_pacemaker_backpressure_deferral_active("queue_saturated", true);
    tel.set_pacemaker_backpressure_deferral_age_ms("queue_saturated", 42);
    tel.observe_pacemaker_backpressure_deferral_duration(
        "queue_saturated",
        Duration::from_millis(15),
    );

    assert_eq!(
        metrics
            .sumeragi_pacemaker_backpressure_deferrals_by_reason_total
            .with_label_values(&["queue_saturated"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_pacemaker_backpressure_deferral_active
            .with_label_values(&["queue_saturated"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_pacemaker_backpressure_deferral_age_ms
            .with_label_values(&["queue_saturated"])
            .get(),
        42
    );
    assert_eq!(
        metrics
            .sumeragi_pacemaker_backpressure_deferral_duration_ms
            .with_label_values(&["queue_saturated"])
            .get_sample_count(),
        1
    );
}

#[test]
fn pacemaker_eval_and_propose_metrics_recorded() {
    let (metrics, tel) = test_telemetry(true);
    tel.observe_pacemaker_eval_ms(Duration::from_millis(3));
    tel.observe_pacemaker_propose_ms(Duration::from_millis(5));
    assert_eq!(metrics.sumeragi_pacemaker_eval_ms.get_sample_count(), 1);
    assert_eq!(metrics.sumeragi_pacemaker_propose_ms.get_sample_count(), 1);
}

#[test]
fn commit_stage_metrics_recorded() {
    let (metrics, tel) = test_telemetry(true);
    tel.observe_commit_stage_ms(CommitStage::QcVerify, 12);
    tel.observe_commit_stage_ms(CommitStage::Persist, 34);
    tel.observe_commit_stage_ms(CommitStage::BlockSync, 56);
    tel.observe_commit_stage_ms(CommitStage::KuraStore, 7);
    tel.observe_commit_stage_ms(CommitStage::StateApply, 9);
    tel.observe_commit_stage_ms(CommitStage::StateCommit, 11);
    assert_eq!(
        metrics
            .sumeragi_commit_stage_ms
            .with_label_values(&["qc_verify"])
            .get_sample_count(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_commit_stage_ms
            .with_label_values(&["persist"])
            .get_sample_count(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_commit_stage_ms
            .with_label_values(&["block_sync"])
            .get_sample_count(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_commit_stage_ms
            .with_label_values(&["kura_store"])
            .get_sample_count(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_commit_stage_ms
            .with_label_values(&["state_apply"])
            .get_sample_count(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_commit_stage_ms
            .with_label_values(&["state_commit"])
            .get_sample_count(),
        1
    );
}

#[test]
fn state_commit_write_lock_metrics_recorded() {
    let (metrics, telemetry) = test_state_telemetry(true);
    telemetry.observe_state_commit_write_lock(Duration::from_millis(12), Duration::from_millis(34));
    assert_eq!(
        metrics.state_commit_write_lock_wait_ms.get_sample_count(),
        1
    );
    assert_eq!(
        metrics.state_commit_write_lock_hold_ms.get_sample_count(),
        1
    );
    assert_eq!(metrics.state_commit_view_lock_wait_ms.get_sample_count(), 1);
    assert_eq!(metrics.state_commit_view_lock_hold_ms.get_sample_count(), 1);
}

#[test]
fn state_commit_view_lock_metrics_remain_compatibility_aliases() {
    let (metrics, telemetry) = test_state_telemetry(true);
    telemetry.observe_state_commit_view_lock(Duration::from_millis(12), Duration::from_millis(34));
    assert_eq!(
        metrics.state_commit_write_lock_wait_ms.get_sample_count(),
        1
    );
    assert_eq!(
        metrics.state_commit_write_lock_hold_ms.get_sample_count(),
        1
    );
    assert_eq!(metrics.state_commit_view_lock_wait_ms.get_sample_count(), 1);
    assert_eq!(metrics.state_commit_view_lock_hold_ms.get_sample_count(), 1);
}

#[test]
fn view_change_proof_metrics_increment() {
    let (metrics, tel) = test_telemetry(true);
    tel.inc_view_change_proof_accepted();
    tel.inc_view_change_proof_stale();
    tel.inc_view_change_proof_rejected();
    assert_eq!(
        metrics
            .sumeragi_view_change_proof_total
            .with_label_values(&["accepted"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_view_change_proof_total
            .with_label_values(&["stale"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_view_change_proof_total
            .with_label_values(&["rejected"])
            .get(),
        1
    );
}

#[test]
fn proposal_gap_metrics_increment() {
    let (metrics, tel) = test_telemetry(true);
    tel.inc_proposal_gap();
    assert_eq!(metrics.sumeragi_proposal_gap_total.get(), 1);
}

#[tokio::test]
async fn ivm_cache_counters_exposed() {
    use ivm::ivm_cache::global_get_with_meta;
    static CACHE_TEST_NONCE: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    // Arrange system and baseline
    let sut = SystemUnderTest::new();
    let stats0 = ivm::ivm_cache::global_stats();
    // Build unique valid code so this test observes its own miss even when
    // other tests have already warmed common HALT programs.
    let nonce = CACHE_TEST_NONCE.fetch_add(1, Ordering::Relaxed);
    let halt = ivm::encoding::wide::encode_halt().to_le_bytes();
    let decoded_ops_added = 257 + nonce;
    let mut code = Vec::new();
    for _ in 0..decoded_ops_added {
        code.extend_from_slice(&halt);
    }
    let mut meta = ivm::ProgramMetadata::default();
    meta.version_minor = 237_u8.wrapping_add(u8::try_from(nonce % 17).expect("nonce fits"));
    // Miss on first get, hit on second
    let _ = global_get_with_meta(&code, &meta).expect("predecode ok");
    let _ = global_get_with_meta(&code, &meta).expect("predecode hit");
    let stats1 = ivm::ivm_cache::global_stats();
    assert!(
        stats1.misses > stats0.misses,
        "test program should add an IVM cache miss"
    );
    assert!(
        stats1.hits > stats0.hits,
        "second lookup should add an IVM cache hit"
    );

    // Force telemetry sync
    sut.force_sync().await;
    let metrics = sut.telemetry.metrics().await;
    // Verify the counters are >= baseline + 1
    assert!(metrics.ivm_cache_misses.get() >= stats1.misses);
    assert!(metrics.ivm_cache_hits.get() >= stats1.hits);
    // Evictions may or may not have changed, but the gauge should be >= baseline
    assert!(metrics.ivm_cache_evictions.get() >= stats0.evictions);
    assert!(
        metrics.ivm_cache_decoded_streams.get() >= stats0.decoded_streams + 1,
        "expected at least one new decoded stream"
    );
    assert!(
        metrics.ivm_cache_decoded_ops_total.get()
            >= stats0.decoded_ops_total + u64::try_from(decoded_ops_added).expect("op count fits"),
        "expected HALT stream decode to add its op count"
    );
    assert!(
        metrics.ivm_cache_decode_time_ns_total.get() >= stats0.decode_time_ns_total,
        "decode time counter must not regress"
    );
    assert_eq!(
        metrics.ivm_cache_decode_failures.get(),
        stats0.decode_failures,
        "decode failures should not increase on successful decode"
    );
}

#[tokio::test]
async fn sumeragi_backpressure_counters_increment() {
    // Build telemetry with metrics enabled
    let (metrics, tel) = test_telemetry(true);
    // Fake peer id via checked fixture key
    let peer = checked_peer_id();
    tel.inc_post_to_peer(&peer);
    tel.inc_bg_post_enqueued("Post");
    tel.inc_bg_post_overflow("Post");
    tel.inc_bg_post_drop("Post");
    assert_eq!(
        metrics
            .sumeragi_post_to_peer_total
            .with_label_values(&[peer.to_string().as_str()])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_bg_post_enqueued_total
            .with_label_values(&["Post"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_bg_post_overflow_total
            .with_label_values(&["Post"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_bg_post_drop_total
            .with_label_values(&["Post"])
            .get(),
        1
    );
}

#[tokio::test]
async fn set_online_peers() {
    let sut = SystemUnderTest::new();
    let peers: HashSet<_> = vec![
        random_peer(socket_addr!(100.100.100.100:80)),
        random_peer(socket_addr!(200.100.30.1:9001)),
    ]
    .into_iter()
    .collect();

    sut.online_peers_tx.send(peers.clone()).unwrap();
    let metrics = sut.telemetry.metrics_fresh().await;

    assert_eq!(metrics.connected_peers.get(), 2);
    assert_eq!(
        metrics
            .p2p_peer_churn_total
            .with_label_values(&["connected"])
            .get(),
        2
    );
    assert_eq!(
        metrics
            .p2p_peer_churn_total
            .with_label_values(&["disconnected"])
            .get(),
        0
    );

    // Remove one peer and ensure churn metrics capture the disconnect event.
    let mut remaining = peers.clone();
    if let Some(to_remove) = remaining.iter().next().cloned() {
        remaining.remove(&to_remove);
    }
    sut.online_peers_tx.send(remaining.clone()).unwrap();
    let metrics = sut.telemetry.metrics_fresh().await;
    assert_eq!(metrics.connected_peers.get(), remaining.len() as u64);
    assert_eq!(
        metrics
            .p2p_peer_churn_total
            .with_label_values(&["connected"])
            .get(),
        2
    );
    assert_eq!(
        metrics
            .p2p_peer_churn_total
            .with_label_values(&["disconnected"])
            .get(),
        1
    );

    // Finally, drop all peers to observe another disconnect increment.
    sut.online_peers_tx.send(HashSet::new()).unwrap();
    let metrics = sut.telemetry.metrics_fresh().await;
    assert_eq!(metrics.connected_peers.get(), 0);
    assert_eq!(
        metrics
            .p2p_peer_churn_total
            .with_label_values(&["disconnected"])
            .get(),
        2
    );
}

#[tokio::test]
async fn connected_peers_zero_when_local_peer_missing_from_world() {
    use tokio::sync::watch;
    let metrics = Arc::new(Metrics::default());
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let world = World::default();
    let state = Arc::new(State::with_telemetry(
        world,
        kura.clone(),
        query_handle,
        StateTelemetry::new(metrics.clone(), true),
    ));
    let (peers_tx, peers_rx) = watch::channel(<_>::default());
    let (_mh, time_source) = TimeSource::new_mock(Duration::default());
    let queue = Arc::new(Queue::test(
        iroha_config::parameters::actual::Queue {
            capacity: nonzero_ext::nonzero!(10usize),
            capacity_per_user: nonzero_ext::nonzero!(10usize),
            transaction_time_to_live: Duration::from_secs(100),
            ..Default::default()
        },
        &time_source,
    ));
    let (local_pk, _) = checked_keypair_with_algorithm(Algorithm::BlsNormal).into_parts();
    let local_peer_id = PeerId::new(local_pk);
    let (telemetry, _child) = start(
        metrics,
        state,
        kura,
        queue,
        peers_rx,
        local_peer_id,
        time_source,
        true,
    );
    let peers: HashSet<_> = vec![
        random_peer(socket_addr!(100.100.100.100:80)),
        random_peer(socket_addr!(200.100.30.1:9001)),
    ]
    .into_iter()
    .collect();
    peers_tx.send(peers).unwrap();

    let metrics = telemetry.metrics().await;
    assert_eq!(metrics.connected_peers.get(), 0);
}

#[tokio::test]
async fn commit_blocks() {
    // this indicates time padding applied in the block builder
    const CORRECTION: u64 = 1;

    let sut = SystemUnderTest::new();

    // commit first (genesis) block
    let block = sut.create_block();
    sut.mock_time_handle.advance(Duration::from_millis(100));
    let block = sut.commit_block(block);
    sut.report_commit_block(&block.as_ref().header()).await;

    let metrics = sut.telemetry.metrics_fresh().await;
    assert_eq!(metrics.block_height.get(), 1);
    assert_eq!(metrics.block_height_non_empty.get(), 1);
    assert_eq!(metrics.last_commit_time_ms.get(), 0); // zero for genesis
    assert_eq!(metrics.last_block_committed_at_ms.get(), 100);
    assert_eq!(metrics.last_non_empty_block_committed_at_ms.get(), 100);

    let first_accepted = metrics.txs.with_label_values(&["accepted"]).get();
    let first_rejected = metrics.txs.with_label_values(&["rejected"]).get();
    let total_first = metrics.txs.with_label_values(&["total"]).get();
    assert_eq!(first_accepted + first_rejected, total_first);
    assert!(total_first >= 1);

    // second block
    let block = sut.create_block();
    sut.mock_time_handle.advance(Duration::from_millis(150));
    let block = sut.commit_block(block);
    sut.report_commit_block(&block.as_ref().header()).await;

    let metrics = sut.telemetry.metrics_fresh().await;
    assert_eq!(metrics.block_height.get(), 2);
    assert_eq!(metrics.block_height_non_empty.get(), 2);
    assert_eq!(metrics.last_commit_time_ms.get(), 150 - CORRECTION);
    assert_eq!(metrics.last_block_committed_at_ms.get(), 250);
    assert_eq!(metrics.last_non_empty_block_committed_at_ms.get(), 250);
    assert_eq!(
        metrics.slot_duration_ms_latest.get(),
        150 - CORRECTION,
        "slot-duration gauge should mirror last commit latency"
    );
    assert_eq!(
        metrics.slot_duration_ms.get_sample_count(),
        2,
        "slot-duration histogram should record each reported block"
    );
    let accepted = metrics.txs.with_label_values(&["accepted"]).get();
    let rejected = metrics.txs.with_label_values(&["rejected"]).get();
    let total = metrics.txs.with_label_values(&["total"]).get();
    assert_eq!(accepted + rejected, total);
    assert!(accepted >= 1, "at least one tx should be accepted");
    assert!(
        total > total_first,
        "tx counters should increase after second block"
    );

    // third block - committed, but not reported yet
    let block = sut.create_block();
    sut.mock_time_handle.advance(Duration::from_millis(170));
    let block = sut.commit_block(block);

    sut.report_commit_block(&block.as_ref().header()).await;

    let metrics = sut.telemetry.metrics_fresh().await;
    assert_eq!(metrics.block_height.get(), 3);
    assert_eq!(metrics.block_height_non_empty.get(), 3);
    assert_eq!(metrics.last_commit_time_ms.get(), 170 - CORRECTION);
    assert_eq!(metrics.last_block_committed_at_ms.get(), 420);
    assert_eq!(metrics.last_non_empty_block_committed_at_ms.get(), 420);
    assert_eq!(metrics.slot_duration_ms_latest.get(), 170 - CORRECTION);
    assert_eq!(metrics.slot_duration_ms.get_sample_count(), 3);
}

#[tokio::test]
async fn tx_counters_ignore_time_trigger_failures() {
    let sut = SystemUnderTest::new();

    let trigger_id: TriggerId = "telemetry_time_trigger".parse().expect("trigger id");
    let missing_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("ghost", "universal").unwrap(),
        "ghost".parse().unwrap(),
    );
    let missing_asset = AssetId::new(missing_def, sut.account_id.clone());
    let action = Action::new(
        [Transfer::asset_quantity(
            missing_asset,
            1_u32,
            sut.account_id.clone(),
        )],
        Repeats::Indefinitely,
        sut.account_id.clone(),
        TimeEventFilter::new(ExecutionTime::PreCommit),
    );
    let trigger = Trigger::new(trigger_id, action);

    let register_tx = sut.accepted_transaction([Register::trigger(trigger)]);
    let register_block = sut.build_block(vec![register_tx]);
    sut.mock_time_handle.advance(Duration::from_millis(100));
    let register_block = sut.commit_block(register_block);
    sut.report_commit_block(&register_block.as_ref().header())
        .await;

    let metrics = sut.telemetry.metrics_fresh().await;
    let base_accepted = metrics.txs.with_label_values(&["accepted"]).get();
    let base_rejected = metrics.txs.with_label_values(&["rejected"]).get();
    let base_total = metrics.txs.with_label_values(&["total"]).get();

    let tx = sut.accepted_transaction([Log::new(Level::INFO, "ok".to_string())]);
    let block = sut.build_block(vec![tx]);
    sut.mock_time_handle.advance(Duration::from_millis(150));
    let block = sut.commit_block(block);
    let mut errors = block.as_ref().errors();
    let (idx, _) = errors
        .next()
        .expect("time trigger should fail in telemetry test");
    assert_eq!(idx, 1, "time trigger failure should follow external tx");
    assert!(errors.next().is_none(), "only time trigger should fail");
    sut.report_commit_block(&block.as_ref().header()).await;

    let metrics = sut.telemetry.metrics_fresh().await;
    let accepted = metrics.txs.with_label_values(&["accepted"]).get();
    let rejected = metrics.txs.with_label_values(&["rejected"]).get();
    let total = metrics.txs.with_label_values(&["total"]).get();

    assert_eq!(
        rejected, base_rejected,
        "time trigger failures should not bump rejected tx count"
    );
    assert_eq!(
        accepted,
        base_accepted + 1,
        "external tx should be accepted"
    );
    assert_eq!(total, accepted + rejected);
    assert!(total > base_total);
}

#[tokio::test]
async fn da_quorum_ratio_tracks_reschedules() {
    const CORRECTION: u64 = 1;
    let sut = SystemUnderTest::new();

    // First block: no reschedules, ratio should be 1.0.
    let block = sut.create_block();
    sut.mock_time_handle.advance(Duration::from_millis(100));
    let block = sut.commit_block(block);
    sut.report_commit_block(&block.as_ref().header()).await;
    let metrics = sut.telemetry.metrics().await;
    assert_eq!(metrics.last_commit_time_ms.get(), 0);
    assert!(
        (metrics.da_quorum_ratio.get() - 1.0).abs() < f64::EPSILON,
        "expected quorum ratio to start at 1.0"
    );

    // Second block: mark a DA reschedule before commit, ratio drops to 0.5.
    let block = sut.create_block();
    sut.mock_time_handle.advance(Duration::from_millis(150));
    sut.telemetry.inc_da_reschedule("npos");
    let block = sut.commit_block(block);
    sut.report_commit_block(&block.as_ref().header()).await;
    let metrics = sut.telemetry.metrics().await;
    assert_eq!(metrics.last_commit_time_ms.get(), 150 - CORRECTION);
    assert!(
        (metrics.da_quorum_ratio.get() - 0.5).abs() < 1e-9,
        "expected quorum ratio of 0.5 after one reschedule"
    );
    assert_eq!(
        metrics
            .sumeragi_rbc_da_reschedule_by_mode_total
            .with_label_values(&["npos"])
            .get(),
        1,
        "mode-tagged DA reschedule counter should increment"
    );
}

#[tokio::test]
async fn rbc_abort_counter_tracks_mode_tag() {
    let sut = SystemUnderTest::new();

    sut.telemetry.inc_rbc_abort("npos");

    let metrics = sut.telemetry.metrics().await;
    assert_eq!(
        metrics
            .sumeragi_rbc_abort_total
            .with_label_values(&["npos"])
            .get(),
        1,
        "mode-tagged RBC abort counter should increment"
    );
}

#[tokio::test]
async fn rbc_rebroadcast_skipped_counter_tracks_kinds() {
    let sut = SystemUnderTest::new();

    let metrics = sut.telemetry.metrics().await;
    let payload_base = metrics
        .sumeragi_rbc_rebroadcast_skipped_total
        .with_label_values(&["payload"])
        .get();
    let ready_base = metrics
        .sumeragi_rbc_rebroadcast_skipped_total
        .with_label_values(&["ready"])
        .get();

    sut.telemetry.inc_rbc_rebroadcast_skipped("payload");
    sut.telemetry.inc_rbc_rebroadcast_skipped("ready");

    assert_eq!(
        metrics
            .sumeragi_rbc_rebroadcast_skipped_total
            .with_label_values(&["payload"])
            .get(),
        payload_base + 1,
        "payload rebroadcast skip counter should increment"
    );
    assert_eq!(
        metrics
            .sumeragi_rbc_rebroadcast_skipped_total
            .with_label_values(&["ready"])
            .get(),
        ready_base + 1,
        "READY rebroadcast skip counter should increment"
    );
}

#[tokio::test]
async fn commit_pipeline_tick_metrics_track_outcome() {
    let sut = SystemUnderTest::new();
    let metrics = sut.telemetry.metrics().await;
    let baseline_idle = metrics
        .sumeragi_commit_pipeline_tick_total
        .with_label_values(&[PERMISSIONED_TAG, "idle"])
        .get();
    let baseline_active = metrics
        .sumeragi_commit_pipeline_tick_total
        .with_label_values(&[PERMISSIONED_TAG, "active"])
        .get();

    sut.telemetry
        .note_commit_pipeline_tick(PERMISSIONED_TAG, false);
    sut.telemetry
        .note_commit_pipeline_tick(PERMISSIONED_TAG, true);

    assert_eq!(
        metrics
            .sumeragi_commit_pipeline_tick_total
            .with_label_values(&[PERMISSIONED_TAG, "idle"])
            .get(),
        baseline_idle + 1,
        "idle outcome counter must advance"
    );
    assert_eq!(
        metrics
            .sumeragi_commit_pipeline_tick_total
            .with_label_values(&[PERMISSIONED_TAG, "active"])
            .get(),
        baseline_active + 1,
        "active outcome counter must advance"
    );
}

#[tokio::test]
async fn prevote_timeout_metrics_track_mode_tags() {
    let sut = SystemUnderTest::new();
    let metrics = sut.telemetry.metrics().await;
    let baseline_permissioned = metrics
        .sumeragi_prevote_timeout_total
        .with_label_values(&[PERMISSIONED_TAG])
        .get();
    let baseline_npos = metrics
        .sumeragi_prevote_timeout_total
        .with_label_values(&[NPOS_TAG])
        .get();

    sut.telemetry.inc_prevote_timeout(PERMISSIONED_TAG);
    sut.telemetry.inc_prevote_timeout(NPOS_TAG);

    assert_eq!(
        metrics
            .sumeragi_prevote_timeout_total
            .with_label_values(&[PERMISSIONED_TAG])
            .get(),
        baseline_permissioned + 1,
        "prevote timeout metric should increment for the Iroha 2 mode tag"
    );
    assert_eq!(
        metrics
            .sumeragi_prevote_timeout_total
            .with_label_values(&[NPOS_TAG])
            .get(),
        baseline_npos + 1,
        "prevote timeout metric should increment for the NPoS mode tag"
    );
}

#[tokio::test]
async fn p2p_queue_drop_labels_reflect_counters() {
    let sut = SystemUnderTest::new();
    // Baseline
    let metrics = sut.telemetry.metrics().await;
    let drops = &metrics.p2p_queue_dropped_total;
    let baseline_high_post = drops.with_label_values(&["High", "Post"]).get();
    let baseline_low_post = drops.with_label_values(&["Low", "Post"]).get();
    let baseline_high_broadcast = drops.with_label_values(&["High", "Broadcast"]).get();
    let baseline_low_broadcast = drops.with_label_values(&["Low", "Broadcast"]).get();

    // Bump P2P counters directly
    iroha_p2p::network::inc_queue_drop_for_test(true, false, 3); // High/Post +3
    iroha_p2p::network::inc_queue_drop_for_test(false, false, 2); // Low/Post +2
    iroha_p2p::network::inc_queue_drop_for_test(true, true, 5); // High/Broadcast +5
    iroha_p2p::network::inc_queue_drop_for_test(false, true, 7); // Low/Broadcast +7

    // Force telemetry to sync metrics from p2p counters
    sut.force_sync().await;
    let metrics = sut.telemetry.metrics().await;
    let drops = &metrics.p2p_queue_dropped_total;
    assert!(drops.with_label_values(&["High", "Post"]).get() >= baseline_high_post + 3);
    assert!(drops.with_label_values(&["Low", "Post"]).get() >= baseline_low_post + 2);
    assert!(drops.with_label_values(&["High", "Broadcast"]).get() >= baseline_high_broadcast + 5);
    assert!(drops.with_label_values(&["Low", "Broadcast"]).get() >= baseline_low_broadcast + 7);
}

#[tokio::test]
async fn p2p_queue_depth_metric_tracks_updates() {
    let sut = SystemUnderTest::new();
    iroha_p2p::network::set_network_safety_queue_depth_for_test(3);
    iroha_p2p::network::set_network_progress_queue_depth_for_test(5);
    iroha_p2p::network::set_network_queue_depth_for_test(true, 12);
    iroha_p2p::network::set_network_queue_depth_for_test(false, 7);

    sut.force_sync().await;
    let metrics = sut.telemetry.metrics().await;
    let depth = &metrics.p2p_queue_depth;
    assert_eq!(depth.with_label_values(&["Safety"]).get(), 3);
    assert_eq!(depth.with_label_values(&["Progress"]).get(), 5);
    assert_eq!(depth.with_label_values(&["High"]).get(), 12);
    assert_eq!(depth.with_label_values(&["Low"]).get(), 7);
}

#[tokio::test]
async fn p2p_subscriber_unrouted_metric_tracks_counter() {
    use iroha_p2p::network::message::Topic;

    let sut = SystemUnderTest::new();
    let metrics = sut.telemetry.metrics().await;
    let baseline = metrics.p2p_subscriber_unrouted_total.get();

    iroha_p2p::network::inc_subscriber_unrouted_for_test(Topic::Consensus, 4);

    sut.force_sync().await;
    let metrics = sut.telemetry.metrics().await;
    assert!(
        metrics.p2p_subscriber_unrouted_total.get() >= baseline + 4,
        "subscriber unrouted metric should track the network counter"
    );
}

#[tokio::test]
async fn p2p_subscriber_queue_full_metric_tracks_counter() {
    use iroha_p2p::network::message::Topic;

    let sut = SystemUnderTest::new();
    let metrics = sut.telemetry.metrics().await;
    let baseline = metrics.p2p_subscriber_queue_full_total.get();

    iroha_p2p::network::inc_subscriber_queue_full_for_test(Topic::Control, 2);

    sut.force_sync().await;
    let metrics = sut.telemetry.metrics().await;
    assert!(
        metrics.p2p_subscriber_queue_full_total.get() >= baseline + 2,
        "subscriber queue-full metric should track the network counter"
    );
}

#[tokio::test]
async fn p2p_subscriber_queue_full_by_topic_tracks_counters() {
    use iroha_p2p::network::{inc_subscriber_queue_full_for_test as bump, message::Topic};

    let sut = SystemUnderTest::new();
    let metrics = sut.telemetry.metrics().await;
    let by = &metrics.p2p_subscriber_queue_full_by_topic_total;
    let mut baseline = BTreeMap::new();
    for topic in [
        "ConsensusSafety",
        "Consensus",
        "ConsensusChunk",
        "Control",
        "BlockSync",
        "TxGossip",
        "PeerGossip",
        "Health",
        "Other",
    ] {
        baseline.insert(topic.to_string(), by.with_label_values(&[topic]).get());
    }

    for &topic in &[
        Topic::ConsensusSafety,
        Topic::Consensus,
        Topic::ConsensusChunk,
        Topic::Control,
        Topic::BlockSync,
        Topic::TxGossip,
        Topic::PeerGossip,
        Topic::Health,
        Topic::Other,
    ] {
        bump(topic, 1);
    }

    sut.force_sync().await;
    let metrics = sut.telemetry.metrics().await;
    let by = &metrics.p2p_subscriber_queue_full_by_topic_total;
    for topic in [
        "ConsensusSafety",
        "Consensus",
        "ConsensusChunk",
        "Control",
        "BlockSync",
        "TxGossip",
        "PeerGossip",
        "Health",
        "Other",
    ] {
        let after = by.with_label_values(&[topic]).get();
        let before = baseline.get(topic).copied().unwrap_or(0);
        assert!(
            after > before,
            "expected {topic} queue-full metric to increase"
        );
    }
}

#[tokio::test]
async fn p2p_subscriber_unrouted_by_topic_tracks_counters() {
    use iroha_p2p::network::{inc_subscriber_unrouted_for_test as bump, message::Topic};

    let sut = SystemUnderTest::new();
    let metrics = sut.telemetry.metrics().await;
    let by = &metrics.p2p_subscriber_unrouted_by_topic_total;
    let mut baseline = BTreeMap::new();
    for topic in [
        "ConsensusSafety",
        "Consensus",
        "ConsensusChunk",
        "Control",
        "BlockSync",
        "TxGossip",
        "PeerGossip",
        "Health",
        "Other",
    ] {
        baseline.insert(topic.to_string(), by.with_label_values(&[topic]).get());
    }

    for &topic in &[
        Topic::ConsensusSafety,
        Topic::Consensus,
        Topic::ConsensusChunk,
        Topic::Control,
        Topic::BlockSync,
        Topic::TxGossip,
        Topic::PeerGossip,
        Topic::Health,
        Topic::Other,
    ] {
        bump(topic, 1);
    }

    sut.force_sync().await;
    let metrics = sut.telemetry.metrics().await;
    let by = &metrics.p2p_subscriber_unrouted_by_topic_total;
    for topic in [
        "ConsensusSafety",
        "Consensus",
        "ConsensusChunk",
        "Control",
        "BlockSync",
        "TxGossip",
        "PeerGossip",
        "Health",
        "Other",
    ] {
        let after = by.with_label_values(&[topic]).get();
        let before = baseline.get(topic).copied().unwrap_or(0);
        assert!(
            after > before,
            "expected {topic} unrouted metric to increase"
        );
    }
}

#[tokio::test]
async fn p2p_overflow_label_matrix_reflects_counters() {
    use iroha_p2p::network::{inc_post_overflow_for_test as bump, message::Topic};
    let sut = SystemUnderTest::new();
    // Baseline read
    let metrics = sut.telemetry.metrics().await;
    let by = &metrics.p2p_post_overflow_by_topic;
    let mut baseline = BTreeMap::new();
    for prio in ["High", "Low"] {
        for topic in [
            "ConsensusSafety",
            "Consensus",
            "Control",
            "BlockSync",
            "TxGossip",
            "PeerGossip",
            "Health",
            "Other",
        ] {
            let v = by.with_label_values(&[prio, topic]).get();
            baseline.insert((prio.to_string(), topic.to_string()), v);
        }
    }

    // Bump P2P network counters for each pair by +1
    let topics = [
        Topic::ConsensusSafety,
        Topic::Consensus,
        Topic::Control,
        Topic::BlockSync,
        Topic::TxGossip,
        Topic::PeerGossip,
        Topic::Health,
        Topic::Other,
    ];
    for &t in &topics {
        bump(true, t, 1);
        bump(false, t, 1);
    }

    // Force sync and assert increments >= 1 for each label pair
    sut.force_sync().await;
    let metrics = sut.telemetry.metrics().await;
    let by = &metrics.p2p_post_overflow_by_topic;
    for prio in ["High", "Low"] {
        for topic in [
            "ConsensusSafety",
            "Consensus",
            "Control",
            "BlockSync",
            "TxGossip",
            "PeerGossip",
            "Health",
            "Other",
        ] {
            let after = by.with_label_values(&[prio, topic]).get();
            let before = baseline
                .get(&(prio.to_string(), topic.to_string()))
                .copied()
                .unwrap_or(0);
            assert!(
                after > before,
                "expected {prio}:{topic} to increase by at least 1"
            );
        }
    }
}

#[test]
fn membership_mismatch_metrics_toggle() {
    let (metrics, telemetry) = test_telemetry(true);
    let peer_id = checked_peer_id();
    let peer_label = peer_id.to_string();

    let counter = metrics
        .sumeragi_membership_mismatch_total
        .with_label_values(&[peer_label.as_str(), "0", "0"]);
    assert_eq!(counter.get(), 0);

    telemetry.note_membership_mismatch(&peer_id, 0, 0);
    assert_eq!(counter.get(), 1);

    let gauge = metrics
        .sumeragi_membership_mismatch_active
        .with_label_values(&[peer_label.as_str()]);
    assert_eq!(gauge.get(), 1);

    telemetry.clear_membership_mismatch(&peer_id);
    assert_eq!(gauge.get(), 0);
}

#[test]
fn rbc_mismatch_metrics_toggle() {
    let (metrics, telemetry) = test_telemetry(true);
    let peer_id = checked_peer_id();
    let peer_label = peer_id.to_string();
    let kind = status::RbcMismatchKind::PayloadHash;

    let counter = metrics
        .sumeragi_rbc_mismatch_total
        .with_label_values(&[peer_label.as_str(), kind.label()]);
    assert_eq!(counter.get(), 0);

    telemetry.inc_rbc_mismatch(&peer_id, kind);
    assert_eq!(counter.get(), 1);
}

#[test]
fn membership_view_hash_metrics_update() {
    let (metrics, telemetry) = test_telemetry(true);
    let hash = [0xABu8; 32];
    telemetry.set_membership_view_hash(12, 3, 5, hash);
    assert_eq!(metrics.sumeragi_membership_height.get(), 12);
    assert_eq!(metrics.sumeragi_membership_view.get(), 3);
    assert_eq!(metrics.sumeragi_membership_epoch.get(), 5);
    let mut truncated = [0u8; 8];
    truncated.copy_from_slice(&hash[..8]);
    let expected = u64::from_be_bytes(truncated);
    assert_eq!(metrics.sumeragi_membership_view_hash.get(), expected);
}

#[test]
#[allow(clippy::too_many_lines)]
fn torii_pre_auth_metrics_track_usage() {
    let (metrics, telemetry) = test_telemetry(true);
    telemetry.inc_torii_pre_auth_reject("rate");
    assert_eq!(
        metrics
            .torii_pre_auth_reject_total
            .with_label_values(&["rate"])
            .get(),
        1
    );
    telemetry.inc_torii_operator_auth("gate", "allowed", "session");
    assert_eq!(
        metrics
            .torii_operator_auth_total
            .with_label_values(&["gate", "allowed", "session"])
            .get(),
        1
    );
    telemetry.inc_torii_operator_auth_lockout("gate", "invalid_session");
    assert_eq!(
        metrics
            .torii_operator_auth_lockout_total
            .with_label_values(&["gate", "invalid_session"])
            .get(),
        1
    );
    telemetry.inc_torii_active_conn("http");
    assert_eq!(
        metrics
            .torii_active_connections_total
            .with_label_values(&["http"])
            .get(),
        1
    );
    telemetry.dec_torii_active_conn("http");
    assert_eq!(
        metrics
            .torii_active_connections_total
            .with_label_values(&["http"])
            .get(),
        0
    );

    telemetry.inc_torii_signature_limit_reject(5, 3, "single");
    assert_eq!(metrics.torii_signature_limit_total.get(), 1);
    assert_eq!(
        metrics
            .torii_signature_limit_by_authority_total
            .with_label_values(&["single"])
            .get(),
        1
    );
    assert_eq!(metrics.torii_signature_limit_last_count.get(), 5);
    assert_eq!(metrics.torii_signature_limit_max.get(), 3);
    telemetry.inc_torii_nts_unhealthy_reject();
    assert_eq!(metrics.torii_nts_unhealthy_reject_total.get(), 1);
    telemetry.inc_torii_multisig_direct_sign_reject();
    assert_eq!(metrics.torii_multisig_direct_sign_reject_total.get(), 1);
    telemetry.inc_torii_attachment_reject("type");
    assert_eq!(
        metrics
            .torii_attachment_reject_total
            .with_label_values(&["type"])
            .get(),
        1
    );
    telemetry.observe_torii_attachment_sanitize_ms(12);
    assert_eq!(
        metrics
            .torii_attachment_sanitize_ms
            .with_label_values::<&str>(&[])
            .get_sample_count(),
        1
    );
    telemetry.inc_sns_registrar_status("ok", "sora");
    assert_eq!(
        metrics
            .sns_registrar_status_total
            .with_label_values(&["ok", "sora"])
            .get(),
        1
    );
    telemetry.inc_torii_api_token_hit("v1/sccp/capabilities", "present");
    assert_eq!(
        metrics
            .torii_api_token_hits_total
            .with_label_values(&["v1/sccp/capabilities", "present"])
            .get(),
        1
    );
    telemetry.disable();
    telemetry.inc_torii_api_token_hit("v1/sccp/capabilities", "present");
    assert_eq!(
        metrics
            .torii_api_token_hits_total
            .with_label_values(&["v1/sccp/capabilities", "present"])
            .get(),
        1,
        "disabled telemetry must not record additional API-token hits"
    );
    telemetry.inc_torii_signature_limit_reject(10, 7, "single");
    assert_eq!(
        metrics.torii_signature_limit_total.get(),
        1,
        "disabled telemetry must not record additional signature-limit increments"
    );
    assert_eq!(
        metrics
            .torii_signature_limit_by_authority_total
            .with_label_values(&["single"])
            .get(),
        1,
        "disabled telemetry must not record labeled signature-limit increments"
    );
    assert_eq!(
        metrics.torii_signature_limit_last_count.get(),
        5,
        "disabled telemetry must not update the last-count gauge"
    );
    telemetry.inc_torii_nts_unhealthy_reject();
    assert_eq!(
        metrics.torii_nts_unhealthy_reject_total.get(),
        1,
        "disabled telemetry must not record additional NTS rejects"
    );
    telemetry.inc_torii_multisig_direct_sign_reject();
    assert_eq!(
        metrics.torii_multisig_direct_sign_reject_total.get(),
        1,
        "disabled telemetry must not record additional direct-sign rejects"
    );
    telemetry.inc_torii_operator_auth("gate", "denied", "missing_session");
    assert_eq!(
        metrics
            .torii_operator_auth_total
            .with_label_values(&["gate", "allowed", "session"])
            .get(),
        1,
        "disabled telemetry must not record operator auth events"
    );
    telemetry.inc_torii_operator_auth_lockout("gate", "missing_session");
    assert_eq!(
        metrics
            .torii_operator_auth_lockout_total
            .with_label_values(&["gate", "invalid_session"])
            .get(),
        1,
        "disabled telemetry must not record operator auth lockouts"
    );
    telemetry.inc_torii_attachment_reject("type");
    assert_eq!(
        metrics
            .torii_attachment_reject_total
            .with_label_values(&["type"])
            .get(),
        1,
        "disabled telemetry must not record attachment rejects"
    );
    telemetry.observe_torii_attachment_sanitize_ms(7);
    assert_eq!(
        metrics
            .torii_attachment_sanitize_ms
            .with_label_values::<&str>(&[])
            .get_sample_count(),
        1,
        "disabled telemetry must not record attachment sanitize latency"
    );
    telemetry.inc_sns_registrar_status("ok", "sora");
    assert_eq!(
        metrics
            .sns_registrar_status_total
            .with_label_values(&["ok", "sora"])
            .get(),
        2,
        "SNS registrar status must continue to track handler outcomes even when periodic telemetry is disabled"
    );
}

#[test]
fn multisig_direct_sign_rejection_metrics_recorded() {
    let (metrics, telemetry) = test_state_telemetry(true);

    record_social_rejection(&telemetry, "multisig_direct_sign");
    assert_eq!(
        metrics
            .social_rejections_total
            .with_label_values(&["multisig_direct_sign"])
            .get(),
        1
    );
    assert_eq!(metrics.multisig_direct_sign_reject_total.get(), 1);

    record_social_rejection(&telemetry, "other_reason");
    assert_eq!(
        metrics
            .social_rejections_total
            .with_label_values(&["other_reason"])
            .get(),
        1
    );
    assert_eq!(
        metrics.multisig_direct_sign_reject_total.get(),
        1,
        "counter should not increment for unrelated social rejections"
    );
}

#[test]
fn sm_syscall_counters_respect_enablement() {
    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.note_sm_syscall_success("hash", "-");
    assert_eq!(
        metrics
            .sm_syscall_total
            .with_label_values(&["hash", "-"])
            .get(),
        1
    );

    telemetry.note_sm_syscall_failure("hash", "-", "disabled");
    assert_eq!(
        metrics
            .sm_syscall_failures_total
            .with_label_values(&["hash", "-", "disabled"])
            .get(),
        1
    );

    telemetry.disable();
    telemetry.note_sm_syscall_success("hash", "-");
    assert_eq!(
        metrics
            .sm_syscall_total
            .with_label_values(&["hash", "-"])
            .get(),
        1,
        "disabled telemetry must not record additional successes"
    );
}

#[test]
fn subscription_billing_counters_respect_enablement() {
    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.record_subscription_billing_attempt("usage");
    telemetry.record_subscription_billing_outcome("usage", "paid");
    assert_eq!(
        metrics
            .subscription_billing_attempts_total
            .with_label_values(&["usage"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .subscription_billing_outcomes_total
            .with_label_values(&["usage", "paid"])
            .get(),
        1
    );

    telemetry.disable();
    telemetry.record_subscription_billing_attempt("fixed");
    telemetry.record_subscription_billing_outcome("fixed", "failed");
    assert_eq!(
        metrics
            .subscription_billing_attempts_total
            .with_label_values(&["fixed"])
            .get(),
        0,
        "disabled telemetry must not record attempts"
    );
    assert_eq!(
        metrics
            .subscription_billing_outcomes_total
            .with_label_values(&["fixed", "failed"])
            .get(),
        0,
        "disabled telemetry must not record outcomes"
    );
}
