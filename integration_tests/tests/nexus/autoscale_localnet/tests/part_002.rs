#[test]
fn strict_scale_in_quorum_accepts_cycle_start_deltas_when_snapshot_races() {
    let baseline_since_cycle_start = vec![AutoscaleTransitionStats::default(); 4];
    let baseline_after_expansion = transition_snapshot(&[(1, 1); 4]);
    let current = baseline_after_expansion.clone();
    let (after_expansion, since_cycle_start) = scale_in_transition_counts(
        &current,
        &baseline_after_expansion,
        Some(&baseline_since_cycle_start),
    );
    assert_eq!(after_expansion, 0);
    assert_eq!(since_cycle_start, Some(4));
    assert!(after_expansion < 3);
    assert!(since_cycle_start.unwrap_or_default() >= 3);
    assert!(scale_in_quorum(after_expansion, since_cycle_start, 3));
}

#[test]
fn strict_scale_in_quorum_rejects_missing_after_expansion_and_cycle_start_deltas() {
    assert!(!scale_in_quorum(2, Some(2), 3));
    assert!(!scale_in_quorum(2, None, 3));
}

#[test]
fn soak_summary_serialization_contains_required_fields() {
    let summary = AutoscaleSoakRunSummary {
        test_name: "nexus_autoscale_soak_expand_contract_cycles_in_localnet".to_owned(),
        started_at_unix_ms: 100,
        ended_at_unix_ms: 200,
        duration_s: 100.0,
        cycles_completed: 4,
        attempts_total: 5,
        attempt_failures_total: 1,
        retries_used_total: 1,
        max_attempt_used_in_any_cycle: 2,
        expansion_timing: SoakTimingSummary {
            min_s: 1.0,
            avg_s: 2.0,
            max_s: 3.0,
        },
        contraction_timing: SoakTimingSummary {
            min_s: 4.0,
            avg_s: 5.0,
            max_s: 6.0,
        },
        quorum_required_max: 3,
        successful_scale_out_min_peers: Some(3),
        direct_applied_committed_lane_block_cycle_count: 2,
        direct_applied_committed_lane_block_min_peers: Some(3),
        required_scale_in_cycle_count: 2,
        required_scale_in_min_quorum_peers: Some(3),
        optional_scale_in_cycle_count: 1,
        scale_out_quorum_misses_total: 0,
        scale_in_post_expansion_quorum_misses_total: 1,
        final_result: "fail".to_owned(),
        failure_cycle: Some(3),
        failure_reason: Some("strict contraction miss".to_owned()),
    };
    let encoded = summary.to_json_value();
    let root = encoded.as_object().expect("summary json must be an object");
    for key in "test_name started_at_unix_ms ended_at_unix_ms duration_s cycles_completed attempts_total attempt_failures_total retries_used_total max_attempt_used_in_any_cycle expansion_time_s_min expansion_time_s_avg expansion_time_s_max contraction_time_s_min contraction_time_s_avg contraction_time_s_max quorum_required_max successful_scale_out_min_peers direct_applied_committed_lane_block_cycle_count direct_applied_committed_lane_block_min_peers required_scale_in_cycle_count required_scale_in_min_quorum_peers optional_scale_in_cycle_count scale_out_quorum_misses_total scale_in_post_expansion_quorum_misses_total final_result failure_cycle failure_reason".split_whitespace() {
        assert!(root.contains_key(key), "missing summary field {key}");
    }
}

#[test]
fn soak_reporter_rejects_successful_cycle_without_fresh_scale_out_quorum() -> Result<()> {
    let stale_expansion_outcome = cycle_outcome((0.001, 20.0), (1, 0, 4, 4), true);
    assert_soak_success_rejected(
        stale_expansion_outcome,
        "fresh scale-out transition quorum miss",
    )
}

#[test]
fn soak_reporter_rejects_successful_cycle_without_scale_in_quorum() -> Result<()> {
    let missing_scale_in_outcome = cycle_outcome((0.001, 20.0), (3, 0, 2, 2), true);
    assert_soak_success_rejected(
        missing_scale_in_outcome,
        "required scale-in transition quorum miss",
    )
}

#[test]
fn soak_reporter_accepts_optional_cycle_without_scale_in_quorum() -> Result<()> {
    let dir = tempdir()?;
    let mut reporter = AutoscaleSoakReporter::new_for_paths(
        dir.path().join("summary.json"),
        dir.path().join("events.jsonl"),
        "strict-soak-regression",
    )?;
    let optional_scale_in_outcome = cycle_outcome((0.001, 0.1), (3, 0, 0, 0), false);

    reporter.record_cycle_success(17, 1, 3, &optional_scale_in_outcome)?;
    assert_eq!(reporter.cycles_completed, 1);
    assert_eq!(reporter.scale_in_post_expansion_quorum_misses_total, 0);
    Ok(())
}

#[test]
fn soak_reporter_summary_records_successful_quorum_minima() -> Result<()> {
    let dir = tempdir()?;
    let summary_path = dir.path().join("summary.json");
    let events_path = dir.path().join("events.jsonl");
    let mut reporter = AutoscaleSoakReporter::new_for_paths(
        summary_path.clone(),
        events_path,
        "strict-soak-regression",
    )?;
    let required_scale_in_outcome = cycle_outcome((0.5, 2.0), (4, 4, 2, 3), true);
    let optional_scale_in_outcome = cycle_outcome((0.4, 0.1), (3, 2, 0, 0), false);

    reporter.record_cycle_success(1, 1, 3, &required_scale_in_outcome)?;
    reporter.record_cycle_success(2, 1, 3, &optional_scale_in_outcome)?;
    reporter.finalize("pass", None, None)?;

    let summary_content = fs::read_to_string(&summary_path)?;
    let summary_json: norito::json::Value = norito::json::from_str(&summary_content)?;
    let root = summary_json
        .as_object()
        .expect("summary payload must be object");
    for (key, expected) in [
        ("quorum_required_max", 3),
        ("successful_scale_out_min_peers", 3),
        ("direct_applied_committed_lane_block_cycle_count", 2),
        ("direct_applied_committed_lane_block_min_peers", 2),
        ("required_scale_in_cycle_count", 1),
        ("required_scale_in_min_quorum_peers", 3),
        ("optional_scale_in_cycle_count", 1),
        ("scale_out_quorum_misses_total", 0),
        ("scale_in_post_expansion_quorum_misses_total", 0),
    ] {
        assert_eq!(
            root.get(key).and_then(norito::json::Value::as_u64),
            Some(expected),
            "unexpected {key}"
        );
    }
    Ok(())
}

#[test]
fn soak_event_serialization_contains_cycle_attempt_and_reason() {
    let event = AutoscaleSoakCycleEvent {
        event_type: "attempt_retry",
        timestamp_unix_ms: 123,
        elapsed_s: 9.0,
        cycle_index: 7,
        attempt: 3,
        quorum_required: 3,
        scale_out_transition_peers: Some(2),
        direct_applied_committed_lane_block_peers: Some(3),
        scale_in_peers_after_expansion: Some(1),
        scale_in_peers_since_cycle_start: Some(4),
        expansion_time_s: Some(2.5),
        contraction_time_s: Some(3.5),
        reason: Some("retrying after timeout".to_owned()),
    };
    let encoded = event.to_json_value();
    let root = encoded.as_object().expect("event json must be an object");
    for (key, expected) in [
        ("cycle_index", 7),
        ("attempt", 3),
        ("direct_applied_committed_lane_block_peers", 3),
    ] {
        assert_eq!(
            root.get(key).and_then(norito::json::Value::as_u64),
            Some(expected)
        );
    }
    assert_eq!(
        root.get("reason").and_then(norito::json::Value::as_str),
        Some("retrying after timeout")
    );
}

#[test]
fn soak_reporter_flushes_artifacts_on_failure() -> Result<()> {
    let temp_dir = tempdir()?;
    let summary_path = temp_dir.path().join("autoscale_soak_summary.json");
    let events_path = temp_dir.path().join("autoscale_soak_events.jsonl");
    let mut reporter =
        AutoscaleSoakReporter::new_for_paths(summary_path.clone(), events_path.clone(), "x")?;
    reporter.record_cycle_start(1, 3)?;
    reporter.record_attempt_start(1, 1, 3, 96)?;
    reporter.record_attempt_failure(1, 1, 3, "forced failure")?;
    reporter.finalize("fail", Some(1), Some("forced failure".to_owned()))?;

    assert!(summary_path.exists(), "summary file must exist");
    assert!(events_path.exists(), "events file must exist");

    let summary_content = fs::read_to_string(&summary_path)?;
    let summary_json: norito::json::Value = norito::json::from_str(&summary_content)?;
    let summary_root = summary_json
        .as_object()
        .expect("summary payload must be object");
    assert_eq!(
        summary_root
            .get("final_result")
            .and_then(norito::json::Value::as_str),
        Some("fail")
    );

    let events_content = fs::read_to_string(&events_path)?;
    assert!(
        events_content.lines().count() >= 3,
        "expected JSONL event lines"
    );
    assert!(
        events_content.contains("\"event_type\":\"run_complete\""),
        "run_complete event must be emitted"
    );
    Ok(())
}

#[test]
fn scale_in_transition_requirement_respects_request_flag() {
    let pre_cycle_snapshot = vec![peer_status(&[(0, 6_000, 12)], &[0], 10); 4];
    let mut post_expansion_snapshot = pre_cycle_snapshot.clone();
    for peer in post_expansion_snapshot.iter_mut().take(3) {
        peer.lanes.push(lane_status(1, 3_000, 3));
        peer.lane_governance_ids.push(1);
    }

    assert!(!requires_scale_in(
        false,
        &post_expansion_snapshot,
        &pre_cycle_snapshot,
        3
    ));
    assert!(requires_scale_in(
        true,
        &post_expansion_snapshot,
        &pre_cycle_snapshot,
        3
    ));
}

#[test]
fn scale_in_transition_requirement_is_disabled_without_expansion_status_quorum() {
    let pre_cycle_snapshot = vec![peer_status(&[(0, 6_000, 12)], &[0], 10); 4];
    let post_expansion_snapshot = pre_cycle_snapshot.clone();

    assert!(!requires_scale_in(
        true,
        &post_expansion_snapshot,
        &pre_cycle_snapshot,
        3
    ));
}

#[test]
fn public_profile_expansion_ignores_wrong_elastic_lane_signal() {
    let pre_cycle_snapshot = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let mut wrong_elastic_snapshot = pre_cycle_snapshot.clone();
    for peer in wrong_elastic_snapshot.iter_mut().take(3) {
        let lane = peer
            .lanes
            .iter_mut()
            .find(|lane| lane.lane_id == 1)
            .expect("wrong elastic lane must exist");
        lane.capacity += 1;
        lane.committed += 1;
    }

    assert!(lane_expanded(
        &wrong_elastic_snapshot,
        Some(&pre_cycle_snapshot),
        1,
        3
    ));
    assert!(!public_profile_expanded(
        &wrong_elastic_snapshot,
        Some(&pre_cycle_snapshot)
    ));
    assert!(!requires_scale_in_for_lane(
        true,
        &wrong_elastic_snapshot,
        &pre_cycle_snapshot,
        PUBLIC_ELASTIC_LANE,
        3
    ));
}

#[test]
fn public_profile_expansion_requires_elastic_lane_three_quorum() {
    let pre_cycle_snapshot = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let mut partial_lane_three_snapshot = pre_cycle_snapshot.clone();
    for peer in partial_lane_three_snapshot.iter_mut().take(2) {
        peer.lanes.push(elastic_lane_status(1_000, 1));
        peer.lane_governance_ids.push(PUBLIC_ELASTIC_LANE);
    }

    assert!(!public_profile_expanded(
        &partial_lane_three_snapshot,
        Some(&pre_cycle_snapshot)
    ));

    partial_lane_three_snapshot[2]
        .lane_commitments
        .push(elastic_lane_commitment(42, 1, 1));
    assert!(public_profile_expanded(
        &partial_lane_three_snapshot,
        Some(&pre_cycle_snapshot)
    ));
}

#[test]
fn public_profile_expansion_rejects_missing_baseline_peer_rows() {
    let full_baseline = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let partial_baseline = full_baseline[..2].to_vec();
    let mut expanded_snapshot = full_baseline.clone();
    for peer in expanded_snapshot.iter_mut().take(3) {
        peer.lanes.push(elastic_lane_status(1_000, 1));
        peer.lane_governance_ids.push(PUBLIC_ELASTIC_LANE);
    }

    assert!(public_profile_expanded(&expanded_snapshot, None));
    assert_eq!(
        public_profile_expansion_count(&expanded_snapshot, Some(&partial_baseline)),
        0,
        "partial baseline snapshots must not contribute expansion status evidence"
    );
    assert!(!public_profile_expanded(
        &expanded_snapshot,
        Some(&partial_baseline)
    ));
    assert!(!lane_expanded(
        &expanded_snapshot,
        Some(&partial_baseline),
        PUBLIC_ELASTIC_LANE,
        2
    ));
}

#[test]
fn public_profile_expansion_rejects_duplicate_elastic_status_rows() {
    let pre_cycle_snapshot = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let mut duplicate_elastic_status = pre_cycle_snapshot.clone();
    for peer in duplicate_elastic_status.iter_mut().take(3) {
        peer.lanes.push(elastic_lane_status(0, 0));
        peer.lanes.push(elastic_lane_status(1_000, 1));
    }

    assert_eq!(
        public_profile_expansion_count(&duplicate_elastic_status, Some(&pre_cycle_snapshot)),
        0,
        "duplicate elastic-lane status rows are malformed evidence, even when one row is active"
    );
    assert!(!public_profile_expanded(
        &duplicate_elastic_status,
        Some(&pre_cycle_snapshot)
    ));
}

#[test]
fn public_profile_status_gate_rejects_transition_only_expansion_signal() {
    let status_without_lane_three = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let baseline_transitions = vec![AutoscaleTransitionStats::default(); 4];
    let transition_snapshot = transition_snapshot(&[(1, 0), (1, 0), (1, 0), (0, 0)]);

    assert!(expanded_or_scaled_out_for_lane(
        &status_without_lane_three,
        None,
        &transition_snapshot,
        &baseline_transitions,
        PUBLIC_ELASTIC_LANE,
        3
    ));
    assert!(!public_profile_expanded(&status_without_lane_three, None));
    assert!(!requires_scale_in_for_lane(
        true,
        &status_without_lane_three,
        &status_without_lane_three,
        PUBLIC_ELASTIC_LANE,
        3
    ));
}

#[test]
fn public_profile_expansion_rejects_stale_elastic_status_without_progress() {
    let stale_elastic_snapshot =
        vec![status_with_declared_lanes(&[0, 1, 2, PUBLIC_ELASTIC_LANE,]); 4];

    assert!(public_profile_expanded(&stale_elastic_snapshot, None));
    assert!(!public_profile_expanded(
        &stale_elastic_snapshot,
        Some(&stale_elastic_snapshot)
    ));
    assert!(!requires_scale_in_for_lane(
        true,
        &stale_elastic_snapshot,
        &stale_elastic_snapshot,
        PUBLIC_ELASTIC_LANE,
        3
    ));
}

#[test]
fn public_profile_expansion_requires_progress_after_stale_commitments() {
    let mut stale_commitments = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    for peer in stale_commitments.iter_mut().take(3) {
        peer.lane_commitments
            .push(elastic_lane_commitment(42, 1, 1));
    }
    let mut progressed_commitments = stale_commitments.clone();
    for peer in progressed_commitments.iter_mut().take(3) {
        peer.lane_commitments[0].block_height = 43;
    }

    assert!(public_profile_expanded(&stale_commitments, None));
    assert!(!public_profile_expanded(
        &stale_commitments,
        Some(&stale_commitments)
    ));
    assert!(public_profile_expanded(
        &progressed_commitments,
        Some(&stale_commitments)
    ));
}

#[test]
fn public_profile_expansion_rejects_ambiguous_latest_commitments() {
    let baseline_without_elastic_commitments = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let mut conflicting_commitments = baseline_without_elastic_commitments.clone();
    for peer in conflicting_commitments.iter_mut().take(3) {
        peer.lane_commitments
            .push(elastic_lane_commitment(42, 1, 1));
        peer.lane_commitments
            .push(elastic_lane_commitment(42, 2, 1));
    }
    assert!(
        peer_lane_commitment_snapshot(&conflicting_commitments[0], PUBLIC_ELASTIC_LANE,).is_none(),
        "conflicting latest commitment rows must be ambiguous"
    );
    assert!(
        !public_profile_expanded(&conflicting_commitments, None),
        "conflicting latest commitment rows must not fake expansion"
    );
    assert!(
        !public_profile_expanded(
            &conflicting_commitments,
            Some(&baseline_without_elastic_commitments)
        ),
        "ambiguous latest commitment rows must not fake a post-baseline lane declaration"
    );

    let mut exact_duplicates = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    for peer in exact_duplicates.iter_mut().take(3) {
        let commitment = elastic_lane_commitment(42, 1, 1);
        peer.lane_commitments.push(commitment.clone());
        peer.lane_commitments.push(commitment);
    }
    assert!(
        peer_lane_commitment_snapshot(&exact_duplicates[0], PUBLIC_ELASTIC_LANE).is_some(),
        "exact duplicate latest commitment rows should remain idempotent"
    );
    assert!(
        public_profile_expanded(&exact_duplicates, None),
        "exact duplicate commitment rows should not hide valid expansion evidence"
    );

    let mut stale_positive_latest_zero = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    for peer in stale_positive_latest_zero.iter_mut().take(3) {
        peer.lane_commitments
            .push(elastic_lane_commitment(41, 1, 1));
        peer.lane_commitments
            .push(elastic_lane_commitment(42, 0, 0));
    }
    assert!(
        !public_profile_expanded(&stale_positive_latest_zero, None),
        "stale commitment activity must not count when the latest row is idle"
    );

    let mut baseline_commitments = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    for peer in baseline_commitments.iter_mut().take(3) {
        peer.lane_commitments
            .push(elastic_lane_commitment(42, 1, 1));
    }
    let mut ambiguous_progress = baseline_commitments.clone();
    for peer in ambiguous_progress.iter_mut().take(3) {
        peer.lane_commitments
            .push(elastic_lane_commitment(43, 2, 2));
        peer.lane_commitments
            .push(elastic_lane_commitment(43, 3, 2));
    }
    assert!(
        !public_profile_expanded(&ambiguous_progress, Some(&baseline_commitments)),
        "ambiguous latest commitment progress must not fake post-baseline expansion"
    );
}

#[test]
fn public_profile_expansion_rejects_ambiguous_baseline_lane_evidence_repairs() {
    let clean = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let status = quorum_pair_mutated(&clean, |baseline, repaired| {
        baseline
            .lanes
            .extend([elastic_lane_status(0, 0), elastic_lane_status(1_000, 1)]);
        repaired.lanes.push(elastic_lane_status(2_000, 2));
    });
    let commitment = quorum_pair_mutated(&clean, |baseline, repaired| {
        baseline.lane_commitments.extend([
            elastic_lane_commitment(42, 1, 1),
            elastic_lane_commitment(42, 2, 1),
        ]);
        repaired
            .lane_commitments
            .push(elastic_lane_commitment(43, 3, 2));
    });
    let committed_block = quorum_pair_mutated(&clean, |baseline, repaired| {
        let certified = certified_lane_block_status(PUBLIC_ELASTIC_LANE, 42, 3, 3);
        let mut drifted = certified.clone();
        drifted.commit_qc_signer_count = 4;
        baseline.committed_lane_blocks.extend([certified, drifted]);
        repaired
            .committed_lane_blocks
            .push(certified_lane_block_status(PUBLIC_ELASTIC_LANE, 43, 3, 3));
    });
    let validator = quorum_pair_mutated(&clean, |baseline, repaired| {
        baseline.lane_validators.extend([
            elastic_lane_validator(0, 0, 0, 0, 7, 42),
            elastic_lane_validator(1, 0, 0, 0, 7, 42),
        ]);
        repaired
            .lane_validators
            .push(elastic_lane_validator(2, 0, 0, 0, 8, 43));
    });

    for (case, (ambiguous_baseline, repaired)) in [
        ("status", status),
        ("commitment", commitment),
        ("committed block", committed_block),
        ("validator", validator),
    ] {
        assert_eq!(
            public_profile_expansion_count(&repaired, Some(&ambiguous_baseline)),
            0,
            "ambiguous baseline {case} rows must not be repairable into fresh expansion"
        );
    }
}

#[test]
fn public_profile_expansion_requires_target_lane_relay_progress() {
    let pre_cycle_snapshot = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let universal = DataSpaceId::UNIVERSAL.as_u64();
    let wrong_lane_relay = quorum_mutated(&pre_cycle_snapshot, |peer| {
        peer.lane_relay.push(descriptor_relay(1, universal, 42));
    });
    assert!(lane_expanded(
        &wrong_lane_relay,
        Some(&pre_cycle_snapshot),
        1,
        3
    ));
    assert_no_public_expansion(&wrong_lane_relay, &pre_cycle_snapshot);

    let duplicate_relay = quorum_mutated(&pre_cycle_snapshot, |peer| {
        let relay = descriptor_relay(PUBLIC_ELASTIC_LANE, universal, 42);
        peer.lane_relay.push(relay.clone());
        peer.lane_relay.push(relay);
    });
    assert!(public_profile_expanded(
        &duplicate_relay,
        Some(&pre_cycle_snapshot)
    ));

    let canonical_relay = descriptor_relay(PUBLIC_ELASTIC_LANE, universal, 42);
    let mut descriptor_drift = canonical_relay.clone();
    descriptor_drift.descriptor_hash =
        Some(Hash::new(b"autoscale-localnet-relay-descriptor-drift"));
    let mut merge_drift = canonical_relay.clone();
    merge_drift.merge_admissible = false;
    let invalid_cases = [
        vec![descriptor_relay(
            PUBLIC_ELASTIC_LANE,
            DataSpaceId::new(42).as_u64(),
            42,
        )],
        vec![relay_snapshot(
            PUBLIC_ELASTIC_LANE,
            universal,
            42,
            None,
            true,
        )],
        vec![relay_snapshot(
            PUBLIC_ELASTIC_LANE,
            universal,
            42,
            Some(Hash::new(b"autoscale-localnet-non-merge-relay")),
            false,
        )],
        vec![canonical_relay.clone(), descriptor_drift],
        vec![canonical_relay.clone(), merge_drift],
    ];
    let mut ambiguous_descriptor_relay = Vec::new();
    for (index, rows) in invalid_cases.into_iter().enumerate() {
        let snapshot = quorum_mutated(&pre_cycle_snapshot, |peer| {
            peer.lane_relay.extend(rows.clone());
        });
        assert_no_public_expansion(&snapshot, &pre_cycle_snapshot);
        if index == 3 {
            ambiguous_descriptor_relay = snapshot;
        }
    }

    let progressed_from_ambiguous_baseline = quorum_mutated(&pre_cycle_snapshot, |peer| {
        peer.lane_relay
            .push(descriptor_relay(PUBLIC_ELASTIC_LANE, universal, 43));
    });
    assert_no_public_expansion(
        &progressed_from_ambiguous_baseline,
        &ambiguous_descriptor_relay,
    );

    let stale_relay = quorum_mutated(&pre_cycle_snapshot, |peer| {
        peer.lane_relay
            .push(descriptor_relay(PUBLIC_ELASTIC_LANE, universal, 42));
    });
    assert!(!public_profile_expanded(&stale_relay, Some(&stale_relay)));

    let mut progressed_relay = stale_relay.clone();
    for peer in progressed_relay.iter_mut().take(3) {
        peer.lane_relay
            .iter_mut()
            .find(|relay| relay.lane_id == PUBLIC_ELASTIC_LANE)
            .expect("elastic-lane relay fixture")
            .block_height += 1;
    }
    assert!(public_profile_expanded(
        &progressed_relay,
        Some(&stale_relay)
    ));
}

#[test]
fn public_profile_contraction_rejects_missing_base_or_lingering_elastic_state() {
    let contracted_public_profile = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    assert!(public_profile_contracted(&contracted_public_profile));

    let missing_base_lane = vec![status_with_declared_lanes(&[0, 1]); 4];
    assert!(!public_profile_contracted(&missing_base_lane));

    let elastic_governance = quorum_mutated(&contracted_public_profile, |peer| {
        peer.lane_governance_ids.push(PUBLIC_ELASTIC_LANE);
    });
    let elastic_commitment = quorum_mutated(&contracted_public_profile, |peer| {
        peer.lane_commitments
            .push(lane_commitment(PUBLIC_ELASTIC_LANE, 42, 1, 1));
    });
    let elastic_relay = quorum_mutated(&contracted_public_profile, |peer| {
        peer.lane_relay.push(relay_snapshot(
            PUBLIC_ELASTIC_LANE,
            DataSpaceId::UNIVERSAL.as_u64(),
            42,
            None,
            false,
        ));
    });
    let wrong_dataspace_relay = quorum_mutated(&contracted_public_profile, |peer| {
        peer.lane_relay.push(descriptor_relay(
            PUBLIC_ELASTIC_LANE,
            DataSpaceId::new(42).as_u64(),
            42,
        ));
    });
    assert!(
        public_profile_contracted(&wrong_dataspace_relay),
        "wrong-dataspace relay rows must not block default-dataspace contraction"
    );

    let ambiguous_relay = quorum_mutated(&contracted_public_profile, |peer| {
        let relay = descriptor_relay(PUBLIC_ELASTIC_LANE, DataSpaceId::UNIVERSAL.as_u64(), 42);
        let mut drifted_relay = relay.clone();
        drifted_relay.descriptor_hash =
            Some(Hash::new(b"autoscale-localnet-contraction-relay-drift"));
        peer.lane_relay.push(relay);
        peer.lane_relay.push(drifted_relay);
    });

    let ambiguous_wrong_dataspace_relay = quorum_mutated(&contracted_public_profile, |peer| {
        let relay = descriptor_relay(PUBLIC_ELASTIC_LANE, DataSpaceId::new(42).as_u64(), 42);
        let mut drifted_relay = relay.clone();
        drifted_relay.descriptor_hash =
            Some(Hash::new(b"autoscale-localnet-wrong-dataspace-relay-drift"));
        peer.lane_relay.push(relay);
        peer.lane_relay.push(drifted_relay);
    });
    assert!(
        public_profile_contracted(&ambiguous_wrong_dataspace_relay),
        "wrong-dataspace ambiguous relay rows must not block default-dataspace contraction"
    );

    let elastic_validator = quorum_mutated(&contracted_public_profile, |peer| {
        peer.lane_validators
            .push(lane_validator(PUBLIC_ELASTIC_LANE, 1, 0, 0, 0, 1, 42));
    });
    for invalid in [
        elastic_governance,
        elastic_commitment,
        elastic_relay,
        ambiguous_relay,
        elastic_validator,
    ] {
        assert!(!public_profile_contracted(&invalid));
    }
}

#[test]
fn public_profile_contraction_rejects_ambiguous_committed_lane_block_rows() {
    let contracted = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let certified = certified_lane_block_status(PUBLIC_ELASTIC_LANE, 42, 3, 3);
    for field in [
        "commit-signer",
        "descriptor-hash",
        "proposal-hash",
        "subject-hash",
        "payload-ownership-hash",
        "rbc-instance-hash",
        "qc-mode",
    ] {
        let drifted = drift_committed_block(certified.clone(), field);
        let snapshot = quorum_mutated(&contracted, |peer| {
            peer.committed_lane_blocks
                .extend([certified.clone(), drifted.clone()]);
        });
        assert!(
            committed_block(&snapshot[0], PUBLIC_ELASTIC_LANE).is_none(),
            "same-height committed lane-block rows with {field} drift must be ambiguous"
        );
        assert_public_profile_evidence_rejected(&snapshot, &contracted);
    }

    let duplicates = quorum_mutated(&contracted, |peer| {
        peer.committed_lane_blocks
            .extend([certified.clone(), certified.clone()]);
    });
    assert!(
        committed_block(&duplicates[0], PUBLIC_ELASTIC_LANE).is_some(),
        "exact duplicate committed lane-block rows should remain idempotent"
    );
    assert!(
        !public_profile_contracted(&duplicates),
        "certified committed lane-block evidence must block lane destruction"
    );
}

#[test]
fn public_profile_contraction_ignores_wrong_dataspace_committed_lane_blocks() {
    let contracted_public_profile = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let mut wrong_dataspace_committed_lane_blocks = contracted_public_profile.clone();
    for peer in wrong_dataspace_committed_lane_blocks.iter_mut().take(3) {
        let mut certified = certified_lane_block_status(PUBLIC_ELASTIC_LANE, 42, 3, 3);
        certified.dataspace_id = 42;
        peer.committed_lane_blocks.push(certified);
    }

    assert!(
        committed_block(
            &wrong_dataspace_committed_lane_blocks[0],
            PUBLIC_ELASTIC_LANE,
        )
        .is_none(),
        "wrong-dataspace committed lane-block rows must not match the retired public-profile route"
    );
    assert!(
        public_profile_contracted(&wrong_dataspace_committed_lane_blocks),
        "wrong-dataspace committed lane-block rows should not block destruction of the default-dataspace elastic lane"
    );
    assert_eq!(
        public_profile_expansion_count(
            &wrong_dataspace_committed_lane_blocks,
            Some(&contracted_public_profile)
        ),
        0,
        "wrong-dataspace committed lane-block rows must not fake expansion either"
    );
}

#[test]
fn public_profile_committed_lane_blocks_require_canonical_quorum_metadata() {
    let contracted = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let mut downgraded = certified_lane_block_status(PUBLIC_ELASTIC_LANE, 42, 1, 1);
    downgraded.validator_count = 4;
    downgraded.min_quorum = 1;
    let overclaimed = certified_lane_block_status(PUBLIC_ELASTIC_LANE, 42, 5, 5);
    let mut impossible = certified_lane_block_status(PUBLIC_ELASTIC_LANE, 42, 67, 67);
    impossible.validator_count = 100;
    impossible.min_quorum = 67;

    for (case, block) in [
        ("downgraded quorum", downgraded),
        ("overclaimed signers", overclaimed),
        ("impossible validator set", impossible),
    ] {
        assert!(
            !committed_lane_block_has_canonical_quorum_metadata(&block),
            "{case} fixture must have non-canonical metadata"
        );
        let snapshot = quorum_mutated(&contracted, |peer| {
            peer.committed_lane_blocks.push(block.clone());
        });
        assert!(
            committed_block(&snapshot[0], PUBLIC_ELASTIC_LANE).is_none(),
            "{case} must not be certified progress"
        );
        assert_public_profile_evidence_rejected(&snapshot, &contracted);
    }
}

#[test]
fn public_profile_contraction_rejects_ambiguous_commitment_rows() {
    let contracted_public_profile = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let mut ambiguous_commitments = contracted_public_profile.clone();
    for peer in ambiguous_commitments.iter_mut().take(3) {
        peer.lane_commitments
            .push(elastic_lane_commitment(42, 0, 0));
        peer.lane_commitments
            .push(elastic_lane_commitment(42, 1, 0));
    }
    assert!(
        peer_lane_commitment_snapshot(&ambiguous_commitments[0], PUBLIC_ELASTIC_LANE).is_none(),
        "conflicting latest commitment rows must be ambiguous"
    );
    assert_public_profile_evidence_rejected(&ambiguous_commitments, &contracted_public_profile);

    let mut exact_terminal_duplicates = contracted_public_profile.clone();
    for peer in exact_terminal_duplicates.iter_mut().take(3) {
        let terminal = elastic_lane_commitment(42, 0, 0);
        peer.lane_commitments.push(terminal.clone());
        peer.lane_commitments.push(terminal);
    }
    assert!(
        peer_lane_commitment_snapshot(&exact_terminal_duplicates[0], PUBLIC_ELASTIC_LANE,)
            .is_some(),
        "exact duplicate terminal commitment rows should remain idempotent"
    );
    assert!(
        !public_profile_contracted(&exact_terminal_duplicates),
        "lingering commitment rows are still lane declarations and must block destruction"
    );
}

#[test]
fn public_profile_contraction_allows_terminal_validator_audit_rows() {
    let contracted_public_profile = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let mut terminal_validator_rows = contracted_public_profile.clone();
    for peer in terminal_validator_rows.iter_mut().take(3) {
        peer.lane_validators
            .push(elastic_lane_validator(0, 0, 0, 0, 7, 42));
    }

    assert!(public_profile_contracted(&terminal_validator_rows));
    assert_eq!(
        public_profile_expansion_count(&terminal_validator_rows, Some(&contracted_public_profile)),
        0,
        "terminal public-validator audit rows must not fake elastic-lane expansion"
    );
}

#[test]
fn public_profile_contraction_rejects_ambiguous_validator_rows() {
    let contracted_public_profile = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let mut ambiguous_validator_rows = contracted_public_profile.clone();
    for peer in ambiguous_validator_rows.iter_mut().take(3) {
        peer.lane_validators
            .push(elastic_lane_validator(0, 0, 0, 0, 7, 42));
        peer.lane_validators
            .push(elastic_lane_validator(1, 0, 0, 0, 7, 42));
    }
    assert!(
        peer_lane_validator_snapshot(&ambiguous_validator_rows[0], PUBLIC_ELASTIC_LANE,).is_none(),
        "conflicting validator rows must be ambiguous"
    );
    assert_public_profile_evidence_rejected(&ambiguous_validator_rows, &contracted_public_profile);

    let mut exact_terminal_duplicates = contracted_public_profile.clone();
    for peer in exact_terminal_duplicates.iter_mut().take(3) {
        let terminal = elastic_lane_validator(0, 0, 0, 0, 7, 42);
        peer.lane_validators.push(terminal.clone());
        peer.lane_validators.push(terminal);
    }
    assert!(
        peer_lane_validator_snapshot(&exact_terminal_duplicates[0], PUBLIC_ELASTIC_LANE,).is_some(),
        "exact duplicate terminal rows should remain idempotent"
    );
    assert!(
        public_profile_contracted(&exact_terminal_duplicates),
        "exact duplicate terminal validator rows should not block contraction"
    );
}

#[test]
fn public_profile_contraction_rejects_revivable_validator_rows() {
    let contracted_public_profile = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let mut jailed_validator_rows = contracted_public_profile.clone();
    for peer in jailed_validator_rows.iter_mut().take(3) {
        peer.lane_validators
            .push(elastic_lane_validator(0, 0, 1, 0, 7, 42));
    }
    assert!(!public_profile_contracted(&jailed_validator_rows));
    assert_eq!(
        public_profile_expansion_count(&jailed_validator_rows, Some(&contracted_public_profile)),
        3,
        "jailed public validators remain live lane-scoped state"
    );

    let mut jailed_with_terminal_noise = jailed_validator_rows.clone();
    for peer in jailed_with_terminal_noise.iter_mut().take(3) {
        let validator = peer
            .lane_validators
            .iter_mut()
            .find(|validator| validator.lane_id == PUBLIC_ELASTIC_LANE)
            .expect("elastic lane validator snapshot");
        validator.total = validator.total.saturating_add(3);
        validator.max_activation_epoch = validator.max_activation_epoch.saturating_add(3);
        validator.max_activation_height = validator.max_activation_height.saturating_add(30);
    }
    assert_eq!(
        public_profile_expansion_count(&jailed_with_terminal_noise, Some(&jailed_validator_rows)),
        0,
        "terminal audit rows beside an already-live validator must not fake fresh expansion progress"
    );

    let mut exiting_validator_rows = contracted_public_profile.clone();
    for peer in exiting_validator_rows.iter_mut().take(3) {
        peer.lane_validators
            .push(elastic_lane_validator(0, 0, 0, 1, 7, 42));
    }
    assert!(!public_profile_contracted(&exiting_validator_rows));
    assert_eq!(
        public_profile_expansion_count(&exiting_validator_rows, Some(&contracted_public_profile)),
        3,
        "exiting public validators remain live until release"
    );
}

#[test]
fn public_profile_contraction_requires_clean_quorum() {
    let mut mixed_snapshot = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    for peer in mixed_snapshot.iter_mut().skip(2) {
        peer.lane_governance_ids.push(PUBLIC_ELASTIC_LANE);
        peer.lane_commitments
            .push(elastic_lane_commitment(42, 1, 1));
    }

    assert!(profile_contracted(
        &mixed_snapshot,
        PUBLIC_BASE_LANES,
        PUBLIC_ELASTIC_LANE,
        2
    ));
    assert!(!public_profile_contracted(&mixed_snapshot));
}

#[test]
fn public_profile_contraction_rejects_zero_capacity_base_lane() {
    let mut zero_capacity_base_lane = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    for peer in zero_capacity_base_lane.iter_mut().take(3) {
        let lane = peer
            .lanes
            .iter_mut()
            .find(|lane| lane.lane_id == 2)
            .expect("base lane must exist");
        lane.capacity = 0;
        lane.committed = 0;
    }

    assert!(!public_profile_contracted(&zero_capacity_base_lane));
}

#[test]
fn public_profile_contraction_rejects_duplicate_base_lane_status_rows() {
    let mut duplicate_base_lane = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    for peer in duplicate_base_lane.iter_mut().take(3) {
        peer.lanes.push(lane_status(2, 9_000, 10));
    }

    assert!(!public_profile_contracted(&duplicate_base_lane));
}

#[test]
fn public_profile_contraction_rejects_duplicate_elastic_status_rows() {
    let contracted_public_profile = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    let mut duplicate_elastic_status = contracted_public_profile.clone();
    for peer in duplicate_elastic_status.iter_mut().take(3) {
        peer.lanes.push(elastic_lane_status(0, 0));
        peer.lanes.push(elastic_lane_status(1_000, 1));
    }
    assert!(
        peer_lane_status(&duplicate_elastic_status[0], PUBLIC_ELASTIC_LANE).is_none(),
        "duplicate elastic-lane status rows must be malformed evidence"
    );
    assert_public_profile_evidence_rejected(&duplicate_elastic_status, &contracted_public_profile);

    let mut exact_terminal_duplicates = contracted_public_profile.clone();
    for peer in exact_terminal_duplicates.iter_mut().take(3) {
        let terminal = elastic_lane_status(0, 0);
        peer.lanes.push(terminal.clone());
        peer.lanes.push(terminal);
    }
    assert!(
        peer_lane_status(&exact_terminal_duplicates[0], PUBLIC_ELASTIC_LANE,).is_none(),
        "exact duplicate terminal status rows are still malformed evidence"
    );
    assert!(
        !public_profile_contracted(&exact_terminal_duplicates),
        "duplicate terminal elastic-lane status rows must not prove safe lane destruction"
    );

    let mut terminal_status = contracted_public_profile.clone();
    for peer in terminal_status.iter_mut().take(3) {
        peer.lanes.push(elastic_lane_status(0, 0));
    }
    assert!(
        peer_lane_status(&terminal_status[0], PUBLIC_ELASTIC_LANE)
            .is_some_and(|lane| lane.capacity == 0 && lane.committed == 0),
        "one terminal status row should remain unambiguous"
    );
    assert!(
        public_profile_contracted(&terminal_status),
        "one terminal elastic-lane status row should remain idle"
    );
}

#[test]
fn public_profile_contraction_rejects_stale_base_declarations_without_active_capacity() {
    let mut stale_base_lane = vec![status_with_declared_lanes(&[0, 1, 2]); 4];
    for peer in stale_base_lane.iter_mut().take(3) {
        peer.lanes.retain(|lane| lane.lane_id != 2);
        peer.lane_governance_ids.push(2);
        peer.lane_commitments.push(lane_commitment(2, 42, 1, 1));
    }

    assert!(!public_profile_contracted(&stale_base_lane));
}

#[test]
fn public_profile_storage_fallback_requires_four_lanes_on_all_peers() {
    assert_eq!(public_storage_snapshot_profile(&[]), (false, false));

    let base = ["lane_000_core", "lane_001_governance", "lane_002_zk"];
    let three_lane_storage = storage_snapshot(&base);
    assert_eq!(
        public_storage_snapshot_profile(&three_lane_storage),
        (false, false)
    );

    let mut partial_four_lane_storage = three_lane_storage.clone();
    for (_, lanes) in partial_four_lane_storage.iter_mut().take(3) {
        lanes.push("lane_003_elastic_lane_3".to_owned());
    }
    assert_eq!(
        public_storage_snapshot_profile(&partial_four_lane_storage),
        (false, false)
    );

    let expanded_segments = [
        "lane_000_core",
        "lane_001_governance",
        "lane_002_zk",
        "lane_003_elastic_lane_3",
    ];
    let expanded_storage = storage_snapshot(&expanded_segments);
    assert_eq!(
        public_storage_snapshot_profile(&expanded_storage),
        (true, true)
    );
    let partial_expanded_storage = &expanded_storage[..3];
    assert_eq!(
        public_storage_snapshot_profile(partial_expanded_storage),
        (false, false)
    );

    let invalid_cases = [
        (
            vec![
                "lane_000_core",
                "lane_001_governance",
                "lane_003_elastic_lane_3",
                "lane_003_duplicate",
            ],
            Some(true),
        ),
        (
            vec![
                "lane_000_core",
                "lane_001_governance",
                "lane_002_zk",
                "lane_003_elastic_lane_3",
                "lane_003shadow",
            ],
            None,
        ),
        (
            vec![
                "lane_000_core",
                "lane_001_governance",
                "lane_002_zk",
                "lane_003_elastic_lane_3",
                "lane_003_duplicate",
            ],
            None,
        ),
    ];
    for (segments, expected_count_only) in invalid_cases {
        let (count_only, exact_profile) = public_storage_profile(&segments);
        if let Some(expected) = expected_count_only {
            assert_eq!(count_only, expected);
        }
        assert!(!exact_profile);
    }
}

#[test]
fn public_profile_storage_fallback_rejects_wrong_elastic_lane_directory() {
    assert_eq!(
        public_storage_profile(&[
            "lane_000_core",
            "lane_001_governance",
            "lane_002_zk",
            "lane_004_elastic_lane_4",
        ]),
        (true, false)
    );
}

#[test]
fn public_profile_storage_fallback_rejects_wrong_elastic_lane_slug() {
    assert_eq!(storage_lane_id("lane_003_duplicate"), Some(3));
    assert_eq!(
        public_storage_profile(&[
            "lane_000_core",
            "lane_001_governance",
            "lane_002_zk",
            "lane_003_duplicate",
        ]),
        (true, false)
    );
}

#[test]
fn public_profile_storage_fallback_rejects_prefix_spoofed_lane_directory() {
    assert_eq!(
        public_storage_profile(&[
            "lane_000_core",
            "lane_001_governance",
            "lane_002_zk",
            "lane_003shadow",
        ]),
        (true, false)
    );
}

#[test]
fn expansion_accepts_scale_out_transition_quorum_without_status_signal() {
    let status_without_expansion = vec![peer_status(&[(0, 6_000, 12)], &[0], 10); 4];
    let baseline_transitions = vec![AutoscaleTransitionStats::default(); 4];
    let transition_snapshot = transition_snapshot(&[(1, 0), (2, 0), (1, 0), (0, 0)]);

    assert!(!expanded_on_quorum(&status_without_expansion, None, 3));
    assert!(scale_out_quorum(
        &transition_snapshot,
        &baseline_transitions,
        3
    ));
    assert!(expanded_or_scaled_out(
        &status_without_expansion,
        None,
        &transition_snapshot,
        &baseline_transitions,
        3
    ));
    assert!(!expanded_or_scaled_out(
        &status_without_expansion,
        None,
        &transition_snapshot,
        &baseline_transitions,
        4
    ));
}

#[test]
fn expansion_requires_active_lane_signal_on_quorum_peers() {
    let status_snapshot = vec![
        peer_status(&[(0, 6_000, 12), (1, 5_000, 4)], &[], 10),
        peer_status(&[(0, 6_000, 12), (1, 4_000, 3)], &[], 10),
        peer_status(&[(0, 6_000, 12), (1, 3_000, 2)], &[], 10),
        peer_status(&[(0, 6_000, 12)], &[], 10),
    ];

    assert!(expanded_on_quorum(&status_snapshot, None, 3));
    assert!(!expanded_on_quorum(&status_snapshot, None, 4));

    let zero_capacity_snapshot = with_lane_activity(&status_snapshot, 1, 0, 0);
    assert!(!expanded_on_quorum(&zero_capacity_snapshot, None, 3));

    let committed_only_snapshot = with_lane_activity(&status_snapshot, 1, 0, 1);
    assert!(expanded_on_quorum(&committed_only_snapshot, None, 3));
}

#[test]
fn expansion_accepts_sumeragi_lane_commitment_activity_on_quorum_peers() {
    let commitment_only_snapshot = vec![
        with_lane_commitments(
            peer_status(&[(0, 6_000, 12), (1, 0, 0)], &[], 10),
            &[(1, 10, 4, 128)],
        ),
        with_lane_commitments(
            peer_status(&[(0, 6_000, 12), (1, 0, 0)], &[], 10),
            &[(1, 10, 2, 64)],
        ),
        with_lane_commitments(
            peer_status(&[(0, 6_000, 12), (1, 0, 0)], &[], 10),
            &[(1, 10, 1, 32)],
        ),
        peer_status(&[(0, 6_000, 12)], &[], 10),
    ];

    assert!(expanded_on_quorum(&commitment_only_snapshot, None, 3));
    assert!(!expanded_on_quorum(&commitment_only_snapshot, None, 4));

    let zero_commitment_activity = commitment_only_snapshot
        .iter()
        .cloned()
        .map(|mut peer| {
            for commitment in &mut peer.lane_commitments {
                commitment.tx_count = 0;
                commitment.teu_total = 0;
            }
            peer
        })
        .collect::<Vec<_>>();
    assert!(!expanded_on_quorum(&zero_commitment_activity, None, 3));
}

#[test]
fn expansion_accepts_lane_declaration_transition_on_quorum_peers() {
    let baseline_snapshot = vec![peer_status(&[(0, 6_000, 12)], &[0], 10); 4];
    let mut declaration_transition_snapshot = vec![peer_status(&[(0, 6_000, 12)], &[0, 1], 11); 3];
    declaration_transition_snapshot.push(peer_status(&[(0, 6_000, 12)], &[0], 11));

    assert!(expanded_on_quorum(
        &declaration_transition_snapshot,
        Some(&baseline_snapshot),
        3
    ));
    assert!(!expanded_on_quorum(
        &declaration_transition_snapshot,
        None,
        3
    ));
}

#[test]
fn expansion_accepts_lane_progress_transition_on_quorum_peers() {
    let baseline_peer = with_lane_commitments(
        peer_status(&[(0, 6_000, 12), (1, 0, 0)], &[0, 1], 10),
        &[(1, 10, 0, 0)],
    );
    let baseline_snapshot = vec![baseline_peer; 4];
    let mut progress_transition_snapshot = vec![
        with_lane_commitments(
            peer_status(&[(0, 6_000, 12), (1, 0, 0)], &[0, 1], 11),
            &[(1, 11, 0, 0)],
        );
        3
    ];
    progress_transition_snapshot.push(with_lane_commitments(
        peer_status(&[(0, 6_000, 12), (1, 0, 0)], &[0, 1], 11),
        &[(1, 10, 0, 0)],
    ));

    assert!(expanded_on_quorum(
        &progress_transition_snapshot,
        Some(&baseline_snapshot),
        3
    ));
    assert!(!expanded_on_quorum(&progress_transition_snapshot, None, 3));
}

#[test]
fn expansion_accepts_lane_validator_transition_on_quorum_peers() {
    let baseline_peer = with_lane_validators(
        peer_status(&[(0, 6_000, 12)], &[0, 1], 10),
        vec![lane_validator(1, 0, 0, 0, 0, 1, 100)],
    );
    let baseline_snapshot = vec![baseline_peer; 4];

    let validator_transition_snapshot = vec![
        with_lane_validators(
            peer_status(&[(0, 6_000, 12)], &[0, 1], 11),
            vec![lane_validator(1, 3, 0, 0, 0, 1, 100)],
        ),
        with_lane_validators(
            peer_status(&[(0, 6_000, 12)], &[0, 1], 11),
            vec![lane_validator(1, 2, 1, 0, 0, 1, 101)],
        ),
        with_lane_validators(
            peer_status(&[(0, 6_000, 12)], &[0, 1], 11),
            vec![lane_validator(1, 1, 0, 0, 0, 2, 102)],
        ),
        with_lane_validators(
            peer_status(&[(0, 6_000, 12)], &[0, 1], 11),
            baseline_snapshot[3].lane_validators.clone(),
        ),
    ];

    assert!(expanded_on_quorum(
        &validator_transition_snapshot,
        Some(&baseline_snapshot),
        3
    ));
    assert!(!expanded_on_quorum(&validator_transition_snapshot, None, 3));
}

#[test]
fn expansion_rejects_ambiguous_lane_validator_rows() {
    let baseline_snapshot = vec![status_with_declared_lanes(&[0]); 4];
    let mut ambiguous_live_rows = baseline_snapshot.clone();
    for peer in ambiguous_live_rows.iter_mut().take(3) {
        peer.lane_validators.extend([
            lane_validator(1, 0, 0, 0, 0, 1, 100),
            lane_validator(1, 1, 0, 0, 0, 1, 100),
        ]);
    }
    assert!(
        peer_lane_validator_snapshot(&ambiguous_live_rows[0], 1).is_none(),
        "conflicting validator rows must not expose a selected live row"
    );
    assert!(
        !expanded_on_quorum(&ambiguous_live_rows, Some(&baseline_snapshot), 3,),
        "conflicting validator rows must not fake post-baseline expansion"
    );
    assert!(
        !expanded_on_quorum(&ambiguous_live_rows, None, 3),
        "conflicting validator rows must not fake current expansion"
    );

    let mut exact_live_duplicates = baseline_snapshot.clone();
    for peer in exact_live_duplicates.iter_mut().take(3) {
        let live = lane_validator(1, 1, 0, 0, 0, 1, 100);
        peer.lane_validators.push(live.clone());
        peer.lane_validators.push(live);
    }
    assert!(
        peer_lane_validator_snapshot(&exact_live_duplicates[0], 1).is_some(),
        "exact duplicate live validator rows should remain idempotent"
    );
    assert!(
        expanded_on_quorum(&exact_live_duplicates, Some(&baseline_snapshot), 3),
        "exact duplicate live validator rows should still prove expansion"
    );
}

#[test]
fn expansion_storage_requires_two_lanes_on_all_peers() {
    let expanded_storage = storage_snapshot(&["lane_000_default", "lane_001_elastic_lane_1"]);
    assert!(expansion_observed_on_storage(&expanded_storage));

    let mut partial_storage = expanded_storage.clone();
    partial_storage[2].1.pop();
    assert!(!expansion_observed_on_storage(&partial_storage));
}

#[test]
fn strict_expansion_requires_fresh_scale_out_delta_after_baseline() {
    let baseline_transitions = transition_snapshot(&[(1, 0), (1, 0), (1, 0), (0, 0)]);
    let stale_current = baseline_transitions.clone();

    assert!(!scale_out_quorum(&stale_current, &baseline_transitions, 3,));

    let fresh_current = transition_snapshot(&[(2, 0), (2, 0), (2, 0), (0, 0)]);
    assert!(scale_out_quorum(&fresh_current, &baseline_transitions, 3,));
}

#[test]
fn contraction_profile_uses_quorum_threshold() {
    let absent_elastic = vec![
        peer_status(&[(0, 9_000, 10)], &[], 10),
        peer_status(&[(0, 8_000, 10)], &[], 10),
        peer_status(&[(0, 7_000, 9)], &[], 10),
    ];
    assert!(contracted_on_quorum(&absent_elastic, 3));
    assert!(!contracted_on_quorum(&absent_elastic, 4));

    let inert_elastic_status_row = vec![peer_status(&[(0, 9_000, 10), (1, 0, 0)], &[], 10)];
    assert!(contracted_on_quorum(&inert_elastic_status_row, 1));

    let elastic_still_declared_in_governance =
        vec![peer_status(&[(0, 9_000, 10), (1, 0, 0)], &[0, 1], 10)];
    assert!(!contracted_on_quorum(
        &elastic_still_declared_in_governance,
        1
    ));

    let elastic_still_active = vec![peer_status(&[(0, 9_000, 10), (1, 1, 1)], &[], 10)];
    assert!(!contracted_on_quorum(&elastic_still_active, 1));
}

#[test]
fn recreated_lane_lifecycle_helpers_ignore_only_historical_retirements() {
    let intent = LaneDrainIntentLogEvidence {
        height: 100,
        close_global_height: 100,
        initial_merged_lane_height: 7,
    };
    let mut evidence = LaneDrainLifecycleLogEvidence {
        intents: BTreeSet::from([intent]),
        commitments: BTreeSet::from([LaneDrainCommitmentLogEvidence {
            height: 90,
            carrier_height: 90,
            final_lane_block_height: 6,
        }]),
        retirement_heights: BTreeSet::from([95]),
    };
    assert!(
        !lifecycle_advanced_after_intent(&evidence, intent),
        "incarnation A history must not make incarnation B appear to have skipped its intent-only phase"
    );
    assert_eq!(first_retirement_height_after(&evidence, 100), None);

    evidence.commitments.insert(LaneDrainCommitmentLogEvidence {
        height: 101,
        carrier_height: 101,
        final_lane_block_height: 7,
    });
    evidence.retirement_heights.extend([99, 102, 104]);
    assert!(lifecycle_advanced_after_intent(&evidence, intent));
    assert_eq!(
        first_retirement_height_after(&evidence, 101),
        Some(102),
        "the recreated-lane observer must select the first strictly post-carrier retirement"
    );
}

#[test]
fn four_peer_byzantine_layers_enable_one_exact_fault_class() {
    let conflicting = byzantine_fault_layer(FourPeerByzantineFault::ConflictingReady);
    let conflicting_rbc = conflicting
        .get("sumeragi")
        .and_then(toml::Value::as_table)
        .and_then(|sumeragi| sumeragi.get("debug"))
        .and_then(toml::Value::as_table)
        .and_then(|debug| debug.get("rbc"))
        .and_then(toml::Value::as_table)
        .expect("conflicting READY layer has an RBC table");
    assert_eq!(
        conflicting_rbc
            .get("conflicting_ready_mask")
            .and_then(toml::Value::as_integer),
        Some(0b1111)
    );
    assert!(!conflicting_rbc.contains_key("duplicate_inits"));

    let duplicate = byzantine_fault_layer(FourPeerByzantineFault::DuplicateInits);
    let duplicate_rbc = duplicate
        .get("sumeragi")
        .and_then(toml::Value::as_table)
        .and_then(|sumeragi| sumeragi.get("debug"))
        .and_then(toml::Value::as_table)
        .and_then(|debug| debug.get("rbc"))
        .and_then(toml::Value::as_table)
        .expect("duplicate INIT layer has an RBC table");
    assert_eq!(
        duplicate_rbc
            .get("duplicate_inits")
            .and_then(toml::Value::as_bool),
        Some(true)
    );
    assert!(!duplicate_rbc.contains_key("conflicting_ready_mask"));
}

#[test]
fn block_index_decoder_requires_an_exact_positive_height_entry() {
    let mut bytes = Vec::new();
    for (offset, length) in [(11_u64, 22_u64), (u64::MAX, 33_u64)] {
        bytes.extend_from_slice(&offset.to_le_bytes());
        bytes.extend_from_slice(&length.to_le_bytes());
    }
    assert_eq!(decode_block_index_entry(&bytes, 1).unwrap(), (11, 22));
    assert_eq!(decode_block_index_entry(&bytes, 2).unwrap(), (u64::MAX, 33));
    assert!(decode_block_index_entry(&bytes, 0).is_err());
    assert!(decode_block_index_entry(&bytes, 3).is_err());
    assert!(decode_block_index_entry(&bytes[..bytes.len() - 1], 2).is_err());
}

#[test]
fn lane_incarnation_marker_mirror_has_canonical_v3_layout() -> Result<()> {
    let marker = LaneIncarnationMarkerV3 {
        version: 3,
        lane_id: LaneId::new(1),
        incarnation: Hash::new(b"four-peer-release-marker-incarnation"),
        activation_height: 42,
        move_target_blocks: Some("retired/blocks".to_owned()),
        move_target_merge: Some("retired/merge.log".to_owned()),
        block_store_digest: Hash::new(b"four-peer-release-marker-blocks"),
        merge_log_digest: Hash::new(b"four-peer-release-marker-merge"),
    };
    let temp = tempdir()?;
    let path = temp.path().join(".lane-incarnation.norito");
    fs::write(&path, marker.encode())?;
    assert_eq!(super::read_lane_incarnation_marker(&path)?, marker);
    Ok(())
}
