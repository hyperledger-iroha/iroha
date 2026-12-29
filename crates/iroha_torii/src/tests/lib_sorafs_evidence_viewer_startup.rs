use super::*;

#[test]
fn runtime_dependency_shape_is_fail_closed() {
    for supplied_mask in 0_u16..128 {
        let supplied = |bit| (supplied_mask & (1_u16 << bit)) != 0_u16;
        let enabled_error = sorafs_evidence_viewer_dependency_error(
            true,
            supplied(0),
            supplied(1),
            supplied(2),
            supplied(3),
            supplied(4),
            supplied(5),
            supplied(6),
        );
        assert_eq!(
            enabled_error,
            (supplied_mask != 0b111_1111)
                .then_some(SORAFS_EVIDENCE_VIEWER_MISSING_RUNTIME_DEPENDENCIES)
        );

        let disabled_error = sorafs_evidence_viewer_dependency_error(
            false,
            supplied(0),
            supplied(1),
            supplied(2),
            supplied(3),
            supplied(4),
            supplied(5),
            supplied(6),
        );
        assert_eq!(
            disabled_error,
            (supplied_mask != 0).then_some(SORAFS_EVIDENCE_VIEWER_UNEXPECTED_RUNTIME_DEPENDENCIES)
        );
    }
}

#[test]
fn launcher_uses_only_the_qualified_checkpoint_store_entry_point() {
    let compact_source: String = include_str!("../lib.rs")
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();

    let qualified_open = [
        "EvidenceViewerServiceV1::",
        "open_with_checkpoint_store(service_config,service_deps,sorafs_node.clone(),",
        "policy.checkpoint_store_handle.clone(),",
    ]
    .concat();
    let revision_pin = ["policy.", "checkpoint_store_revision"].concat();
    let digest_pin = ["policy.", "checkpoint_store_policy_digest"].concat();
    let archive_handle_pin = ["policy.", "compaction_archive_handle"].concat();
    let archive_revision_pin = ["policy.", "compaction_archive_revision"].concat();
    let archive_policy_pin = ["policy.", "compaction_archive_policy_digest"].concat();
    let archive_id_pin = ["policy.", "compaction_archive_id"].concat();
    let archive_key_pin = ["policy.", "compaction_archive_public_key"].concat();
    let publisher_handle_pin = ["policy.", "transparency_publisher_handle"].concat();
    let publisher_revision_pin = ["policy.", "transparency_publisher_revision"].concat();
    let publisher_policy_pin = ["policy.", "transparency_publisher_policy_digest"].concat();
    let publisher_key_pin = ["policy.", "transparency_publisher_public_key"].concat();
    let providerless_open = [
        "EvidenceViewerServiceV1::",
        "open(service_config,service_deps,sorafs_node.clone())",
    ]
    .concat();

    assert!(compact_source.contains(&qualified_open));
    assert!(compact_source.contains(&revision_pin));
    assert!(compact_source.contains(&digest_pin));
    assert!(compact_source.contains(&archive_handle_pin));
    assert!(compact_source.contains(&archive_revision_pin));
    assert!(compact_source.contains(&archive_policy_pin));
    assert!(compact_source.contains(&archive_id_pin));
    assert!(compact_source.contains(&archive_key_pin));
    assert!(compact_source.contains(&publisher_handle_pin));
    assert!(compact_source.contains(&publisher_revision_pin));
    assert!(compact_source.contains(&publisher_policy_pin));
    assert!(compact_source.contains(&publisher_key_pin));
    assert!(compact_source.contains("compaction_archive,"));
    assert!(compact_source.contains(
        "EvidenceViewerTransparencyProducerV1::try_new(producer_config,transparency_publisher)"
    ));
    assert!(compact_source.contains("producer.reconcile().is_ok()"));
    assert!(!compact_source.contains(&providerless_open));
}

#[test]
fn launcher_uses_bounded_archive_compaction_without_a_fallback() {
    let compact_source: String = include_str!("../lib.rs")
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let mock_archive_constructor = ["MockCompactionArchive", "::new"].concat();

    assert!(
        compact_source
            .contains("self.spawn_evidence_viewer_compaction_worker(shutdown_signal.clone())")
    );
    assert!(compact_source.contains("service.compact_expired_tick(now_unix_ms)"));
    assert!(compact_source.contains(
        "publish_evidence_viewer_transparency_tick(service.as_ref(),transparency_producer.as_ref())"
    ));
    assert!(compact_source.contains("Duration::from_millis(service.compaction_interval_ms())"));
    assert!(!compact_source.contains(&mock_archive_constructor));
}

#[test]
fn transparency_retry_backoff_is_bounded_and_deterministic() {
    assert_eq!(evidence_viewer_transparency_backoff_ticks(0), 0);
    assert_eq!(evidence_viewer_transparency_backoff_ticks(1), 1);
    assert_eq!(evidence_viewer_transparency_backoff_ticks(2), 3);
    assert_eq!(evidence_viewer_transparency_backoff_ticks(3), 7);
    assert_eq!(evidence_viewer_transparency_backoff_ticks(u8::MAX), 7);
    assert_eq!(EVIDENCE_VIEWER_TRANSPARENCY_PAGE_ITEMS_V1, 256);
    assert_eq!(EVIDENCE_VIEWER_TRANSPARENCY_MAX_PAGES_PER_TICK_V1, 16);
}

#[tokio::test]
async fn evidence_viewer_compaction_supervision_joins_on_normal_shutdown() {
    let shutdown = ShutdownSignal::new();
    let worker_shutdown = shutdown.clone();
    let worker_joined = Arc::new(AtomicBool::new(false));
    let worker_joined_after_stop = Arc::clone(&worker_joined);
    let worker = EvidenceViewerCompactionWorkerHandle::new(tokio::spawn(async move {
        worker_shutdown.receive().await;
        worker_joined_after_stop.store(true, AtomicOrdering::Release);
    }));
    let server_shutdown = shutdown.clone();
    let server = async move {
        server_shutdown.receive().await;
        Ok::<(), std::io::Error>(())
    };

    let supervised_shutdown = shutdown.clone();
    let supervision = tokio::spawn(async move {
        supervise_evidence_viewer_compaction_worker(supervised_shutdown, Some(worker), server).await
    });
    tokio::task::yield_now().await;
    shutdown.send();

    let server_result = tokio::time::timeout(Duration::from_secs(1), supervision)
        .await
        .expect("normal compaction shutdown must not hang")
        .expect("compaction supervisor task must not panic")
        .expect("normal compaction shutdown must not fail supervision");
    server_result.expect("test Torii server must stop cleanly");
    assert!(worker_joined.load(AtomicOrdering::Acquire));
}

#[tokio::test]
async fn evidence_viewer_compaction_supervision_fails_closed_on_unexpected_exit() {
    let shutdown = ShutdownSignal::new();
    let worker = EvidenceViewerCompactionWorkerHandle::new(tokio::spawn(async move {}));
    let server_shutdown = shutdown.clone();
    let server_observed_shutdown = Arc::new(AtomicBool::new(false));
    let server_observed_shutdown_after_stop = Arc::clone(&server_observed_shutdown);
    let server = async move {
        server_shutdown.receive().await;
        server_observed_shutdown_after_stop.store(true, AtomicOrdering::Release);
        Ok::<(), std::io::Error>(())
    };

    let failure = tokio::time::timeout(
        Duration::from_secs(1),
        supervise_evidence_viewer_compaction_worker(shutdown.clone(), Some(worker), server),
    )
    .await
    .expect("unexpected compaction exit must not hang")
    .expect_err("unexpected compaction exit must fail supervision");

    assert_eq!(
        failure,
        EvidenceViewerCompactionSupervisionFailure::WorkerExitedUnexpectedly
    );
    assert!(shutdown.is_sent());
    assert!(server_observed_shutdown.load(AtomicOrdering::Acquire));
}

#[tokio::test]
async fn evidence_viewer_compaction_supervision_fails_closed_on_panic() {
    let shutdown = ShutdownSignal::new();
    let worker = EvidenceViewerCompactionWorkerHandle::new(tokio::spawn(async move {
        panic!("injected evidence-viewer compaction worker panic");
    }));
    let server_shutdown = shutdown.clone();
    let server = async move {
        server_shutdown.receive().await;
        Ok::<(), std::io::Error>(())
    };

    let failure = tokio::time::timeout(
        Duration::from_secs(1),
        supervise_evidence_viewer_compaction_worker(shutdown.clone(), Some(worker), server),
    )
    .await
    .expect("panicked compaction worker supervision must not hang")
    .expect_err("panicked compaction worker must fail supervision");

    assert_eq!(
        failure,
        EvidenceViewerCompactionSupervisionFailure::WorkerPanicked
    );
    assert!(shutdown.is_sent());
}

#[test]
fn startup_failure_is_typed_and_payload_free() {
    let error = Error::SorafsEvidenceViewerStartup {
        code: SORAFS_EVIDENCE_VIEWER_INITIALIZATION_FAILED,
    };

    assert_eq!(error.status_code(), StatusCode::SERVICE_UNAVAILABLE);
    let envelope = error.into_envelope();
    assert_eq!(envelope.code(), "sorafs_evidence_viewer_startup_error");
    assert_eq!(
        envelope.message(),
        "SoraFS evidence-viewer runtime failed to start"
    );
    assert!(!envelope.message().contains("initialization_failed"));
}
