#[cfg(unix)]
#[test]
fn write_atomic_rejects_symlink_output() {
    let dir = tempdir().expect("tempdir");
    let temp_path = canonical_temp_path(&dir);
    let root_guard =
        GovernanceFilesystemRootGuard::capture_writer(&temp_path).expect("retain test root");
    let target_path = temp_path.join("target.to");
    fs::write(&target_path, b"unchanged\n").expect("write target");
    let output_path = temp_path.join("governance.to");
    std::os::unix::fs::symlink(&target_path, &output_path).expect("create symlink");

    let err =
        write_atomic(&root_guard, &output_path, b"replace").expect_err("reject symlink output");
    let message = err.to_string();

    assert!(
        message.contains("regular file") || message.contains("reparse"),
        "unexpected error: {message}"
    );
    assert_eq!(fs::read(&target_path).expect("read target"), b"unchanged\n");
}

#[test]
fn write_atomic_surfaces_post_rename_directory_sync_failure() {
    let dir = tempdir().expect("tempdir");
    let output_path = dir.path().join("governance.to");
    let error = write_atomic_with_directory_sync(&output_path, b"committed", |_| {
        Err(io::Error::other("injected directory sync failure"))
    })
    .expect_err("directory sync failure must be reported");

    assert!(
        error
            .to_string()
            .contains("injected directory sync failure")
    );
    assert_eq!(
        fs::read(&output_path).expect("renamed output remains visible"),
        b"committed",
        "the caller must treat this as committed-unknown and retry idempotently"
    );
}

#[cfg(unix)]
#[test]
fn write_atomic_rejects_symlink_parent() {
    let dir = tempdir().expect("tempdir");
    let temp_path = canonical_temp_path(&dir);
    let root_guard =
        GovernanceFilesystemRootGuard::capture_writer(&temp_path).expect("retain test root");
    let real_dir = temp_path.join("real");
    fs::create_dir(&real_dir).expect("create real dir");
    let linked_dir = temp_path.join("linked");
    std::os::unix::fs::symlink(&real_dir, &linked_dir).expect("create symlink");
    let output_path = linked_dir.join("governance.to");

    let err =
        write_atomic(&root_guard, &output_path, b"replace").expect_err("reject symlink parent");
    let message = err.to_string();

    assert!(
        message.contains("directory")
            || message.contains("symbolic")
            || message.contains("reparse"),
        "unexpected error: {message}"
    );
    assert!(
        !real_dir.join("governance.to").exists(),
        "symlink parent should not receive output"
    );
}

#[cfg(unix)]
#[test]
fn open_atomic_temp_file_rejects_preexisting_symlink() {
    let dir = tempdir().expect("tempdir");
    let temp_path = canonical_temp_path(&dir);
    let target_path = temp_path.join("target.tmp");
    fs::write(&target_path, b"unchanged\n").expect("write target");
    let tmp_path = temp_path.join(".governance.to.tmp");
    std::os::unix::fs::symlink(&target_path, &tmp_path).expect("create symlink");

    let err = open_atomic_temp_file(&tmp_path).expect_err("reject temp symlink");
    let message = err.to_string();

    assert!(
        message.contains("failed to create atomic temp"),
        "unexpected error: {message}"
    );
    assert_eq!(fs::read(&target_path).expect("read target"), b"unchanged\n");
}

#[test]
fn filesystem_publisher_writes_gc_audit_files() {
    let temp = tempdir().expect("tempdir");
    let publisher = signed_runtime_publisher(temp.path());

    let payload = GcAuditPayloadV1 {
        version: GC_AUDIT_PAYLOAD_VERSION_V1,
        manifest_digest: [0x33; 32],
        provider_id: [0x44; 32],
        evicted_at_unix: 1_700_000_333,
        freed_bytes: 4_096,
        reason: "retention_expired".into(),
        blocked_reason: None,
    };
    let header = SorafsAuditHeaderV1 {
        sequence: 7,
        occurred_at_unix: payload.evicted_at_unix,
        signer: GC_AUDIT_SIGNER_V1.into(),
        payload_digest: gc_audit_payload_digest_v1(&payload).expect("audit digest"),
    };
    let event = GcAuditEventV1 {
        version: GC_AUDIT_EVENT_VERSION_V1,
        header,
        payload,
    };
    let encoded = norito::to_bytes(&event).expect("encode GC audit event");

    publisher
        .publish_gc_audit_event(&event, &encoded)
        .expect("publish gc audit");

    let dir = temp.path().join("gc").join("audit");
    let entries = fs::read_dir(&dir)
        .expect("directory exists")
        .map(|entry| entry.expect("dir entry").path())
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), 4, "expected encoded + json + digests");

    let json_path = entries
        .iter()
        .find(|path| path.extension().map(|ext| ext == "json").unwrap_or(false))
        .expect("json artefact present");
    let json_bytes = fs::read(json_path).expect("read json");
    let value: JsonValue = norito::json::from_slice(&json_bytes).expect("json should parse");
    let reason = value
        .get("metadata")
        .and_then(|meta| meta.get("reason"))
        .and_then(JsonValue::as_str)
        .expect("reason");
    assert_eq!(reason, "retention_expired");
    assert_single_runtime_external(temp.path(), "gc_audit", &encoded);
}

#[test]
fn filesystem_publisher_writes_reconciliation_report_files() {
    let temp = tempdir().expect("tempdir");
    let publisher = signed_runtime_publisher(temp.path());

    let report = SorafsReconciliationReportV1 {
        version: SORAFS_RECONCILIATION_REPORT_VERSION_V1,
        provider_id: [0x55; 32],
        generated_at_unix: 1_700_000_444,
        repair_snapshot_hash: [0x01; 32],
        retention_snapshot_hash: [0x02; 32],
        gc_snapshot_hash: [0x03; 32],
        repair_task_count: 2,
        retention_manifest_count: 3,
        gc_evictions_total: 4,
        gc_freed_bytes_total: 5,
        divergence_count: 1,
        appeal_finance: None,
    };
    let encoded = norito::to_bytes(&report).expect("encode reconciliation report");

    publisher
        .publish_reconciliation_report(&report, &encoded)
        .expect("publish reconciliation report");

    let dir = temp.path().join("reconciliation");
    let entries = fs::read_dir(&dir)
        .expect("directory exists")
        .map(|entry| entry.expect("dir entry").path())
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), 4, "expected encoded + json + digests");

    let json_path = entries
        .iter()
        .find(|path| path.extension().map(|ext| ext == "json").unwrap_or(false))
        .expect("json artefact present");
    let json_bytes = fs::read(json_path).expect("read json");
    let value: JsonValue = norito::json::from_slice(&json_bytes).expect("json should parse");
    let metadata = value
        .get("metadata")
        .and_then(JsonValue::as_object)
        .expect("metadata");
    let provider = metadata
        .get("provider")
        .and_then(JsonValue::as_str)
        .expect("provider");
    let divergence = metadata
        .get("divergence_count")
        .and_then(JsonValue::as_u64)
        .expect("divergence_count");
    assert_eq!(provider, hex::encode(report.provider_id));
    assert_eq!(divergence, 1);
    assert_single_runtime_external(temp.path(), "reconciliation", &encoded);
}
