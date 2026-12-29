#[cfg(unix)]
#[test]
fn restart_rejects_hardlinked_persistent_artifacts() {
    for artifact_name in ["index", MANIFEST_FILE_NAME, METADATA_FILE_NAME] {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let payload = b"hard-linked storage metadata";
        let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC8);
        let artifact_path = if artifact_name == "index" {
            backend.index_path.clone()
        } else {
            backend.manifests_dir.join(manifest_id).join(artifact_name)
        };
        let alias_path = canonical_temp_path(&temp_dir).join(format!("{artifact_name}.alias"));
        fs::hard_link(&artifact_path, &alias_path).expect("create artifact hard link");
        drop(backend);

        assert!(
            matches!(
                StorageBackend::new(config),
                Err(StorageError::CorruptStorageState { .. })
            ),
            "hard-linked {artifact_name} must be rejected"
        );
    }
}

#[test]
fn restart_rejects_oversized_metadata_before_allocation() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"bounded metadata loading";
    let (config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xC5);
    let metadata_path = backend
        .manifests_dir
        .join(manifest_id)
        .join(METADATA_FILE_NAME);
    drop(backend);
    fs::OpenOptions::new()
        .write(true)
        .open(&metadata_path)
        .expect("open metadata")
        .set_len(MAX_MANIFEST_METADATA_BYTES + 1)
        .expect("extend metadata sparsely");

    assert_corrupt_storage_state(config);
}

#[test]
fn write_atomic_uses_added_extension_and_cleans_up_temp_file() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let temp_path = canonical_temp_path(&temp_dir);
    let target_with_ext = temp_path.join("bundle.car");

    write_atomic(&target_with_ext, b"hello").expect("write with extension");
    assert_eq!(fs::read(&target_with_ext).expect("read bundle"), b"hello");
    assert!(
        !target_with_ext.with_added_extension(ATOMIC_EXT).exists(),
        "temporary file should not remain on disk"
    );

    let target_no_ext = temp_path.join("manifest");
    write_atomic(&target_no_ext, b"x").expect("write without extension");
    assert_eq!(fs::read(&target_no_ext).expect("read manifest"), b"x");
    assert!(
        !target_no_ext.with_added_extension(ATOMIC_EXT).exists(),
        "temporary file should be removed even when original path has no extension"
    );
}

#[test]
fn write_atomic_reports_post_rename_directory_sync_failure() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let target = canonical_temp_path(&temp_dir).join("index.norito");
    fs::write(&target, b"old").expect("seed target");

    let error = write_atomic_with_directory_sync(&target, b"new", |_| {
        Err(io::Error::other("injected directory sync failure"))
    })
    .expect_err("post-rename sync failure must be classified");

    assert!(matches!(
        error,
        AtomicWriteError::DurabilityUncertain { .. }
    ));
    assert_eq!(
        fs::read(&target).expect("read committed replacement"),
        b"new",
        "rename committed even though directory durability is uncertain"
    );
    let leftovers = atomic_temp_leftovers(
        target.parent().expect("target parent"),
        "read target parent",
    );
    assert!(leftovers.is_empty(), "temporary file must not remain");
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
#[test]
fn pinned_atomic_parent_rename_cannot_be_redirected_by_path_swap() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let root = canonical_temp_path(&temp_dir);
    let parent = root.join("live");
    let moved_parent = root.join("moved");
    let redirect = root.join("redirect");
    fs::create_dir(&parent).expect("create live parent");
    fs::create_dir(&redirect).expect("create redirect parent");
    let temporary = parent.join("index.tmp");
    let destination = parent.join("index");
    fs::write(&temporary, b"pinned").expect("write pinned temporary");
    let pinned = AtomicParentDirectory::open(&parent).expect("pin live parent");

    fs::rename(&parent, &moved_parent).expect("move pinned parent");
    std::os::unix::fs::symlink(&redirect, &parent).expect("redirect live parent path");
    assert!(
        pinned.verify_path_identity().is_err(),
        "path identity change must be detected"
    );
    pinned
        .rename_entry(&temporary, &destination)
        .expect("descriptor-relative rename remains inside pinned directory");

    assert_eq!(
        fs::read(moved_parent.join("index")).expect("read pinned destination"),
        b"pinned"
    );
    assert!(
        !redirect.join("index").exists(),
        "swapped path must not receive the committed entry"
    );
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
#[test]
fn post_rename_parent_path_swap_is_durability_uncertain_not_precommit() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let root = canonical_temp_path(&temp_dir);
    let parent = root.join("live");
    let moved_parent = root.join("moved");
    let redirect = root.join("redirect");
    fs::create_dir(&parent).expect("create live parent");
    fs::create_dir(&redirect).expect("create redirect parent");
    let target = parent.join("index");
    fs::write(&target, b"old").expect("seed target");

    let error = write_atomic_with_directory_sync(&target, b"new", |pinned| {
        fs::rename(&parent, &moved_parent)?;
        std::os::unix::fs::symlink(&redirect, &parent)?;
        pinned.sync()
    })
    .expect_err("post-rename parent identity loss must be uncertain");

    assert!(matches!(
        error,
        AtomicWriteError::DurabilityUncertain { .. }
    ));
    assert_eq!(
        fs::read(moved_parent.join("index")).expect("read committed replacement"),
        b"new"
    );
    assert!(
        !redirect.join("index").exists(),
        "swapped parent must not receive the replacement"
    );
}

#[cfg(unix)]
#[test]
fn atomic_temp_commit_validation_rejects_path_replacement_and_hardlinks() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let root = canonical_temp_path(&temp_dir);
    let temporary = root.join("index.tmp");
    let displaced = root.join("index.displaced");
    let mut file = open_atomic_temp_file(&temporary).expect("open atomic temporary");
    file.write_all(b"stable").expect("write temporary");
    file.sync_all().expect("sync temporary");
    let stable = file.metadata().expect("capture stable temporary identity");
    validate_atomic_open_file_identity(
        &temporary,
        &file,
        &stable,
        b"stable".len(),
        "atomic temporary",
    )
    .expect("stable temporary is accepted");

    fs::hard_link(&temporary, root.join("index.alias")).expect("hard-link temporary");
    assert!(
        validate_atomic_open_file_identity(
            &temporary,
            &file,
            &stable,
            b"stable".len(),
            "atomic temporary",
        )
        .is_err(),
        "a second hard link must invalidate the temporary"
    );
    fs::remove_file(root.join("index.alias")).expect("remove hard-link alias");

    fs::rename(&temporary, &displaced).expect("displace opened temporary");
    fs::write(&temporary, b"stable").expect("replace temporary path with same-size inode");
    assert!(
        validate_atomic_open_file_identity(
            &temporary,
            &file,
            &stable,
            b"stable".len(),
            "atomic temporary",
        )
        .is_err(),
        "same-size path replacement must not retain trusted identity"
    );
}

#[test]
fn uncertain_commit_fail_stops_subsequent_storage_operations() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"fail-stop durability payload";
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD3);
    let uncertainty = AtomicWriteError::DurabilityUncertain {
        path: backend.index_path.clone(),
        source: io::Error::other("injected directory sync failure"),
    };
    backend.fail_stop_durability(&uncertainty);

    assert!(matches!(
        backend.read_payload_range(&manifest_id, 0, 1),
        Err(StorageError::DurabilityPoisoned { .. })
    ));

    let plan = single_file_plan(payload).expect("plan");
    let manifest = test_manifest(payload, &plan, 0xD4);
    let mut reader = &payload[..];
    assert!(matches!(
        backend.ingest_manifest(&manifest, &plan, &mut reader),
        Err(StorageError::DurabilityPoisoned { .. })
    ));
}

#[test]
fn repair_replacement_fail_stops_after_post_rename_sync_failure() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let payload = b"repair replacement durability payload";
    let (_config, backend, manifest_id) = ingest_test_payload(&temp_dir, payload, 0xD5);

    let replacement = backend
        .with_manifest_io(&manifest_id, |manifest| {
            let chunk = manifest.chunk(0).expect("repair chunk").clone();
            backend.replace_chunk_for_repair_with_directory_sync(manifest, &chunk, payload, |_| {
                Err(io::Error::other("injected repair directory sync failure"))
            })
        })
        .expect("acquire repair lifecycle lease");

    assert!(matches!(
        replacement,
        Err(StorageError::DurabilityUncertain { .. })
    ));
    assert!(matches!(
        backend.ensure_durability_healthy(),
        Err(StorageError::DurabilityPoisoned { .. })
    ));
}

#[test]
fn write_atomic_allows_concurrent_writes_to_same_target() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let temp_path = canonical_temp_path(&temp_dir);
    let target = temp_path.join("index.norito");
    let payloads = (0..16)
        .map(|idx| format!("payload-{idx}").into_bytes())
        .collect::<Vec<_>>();

    std::thread::scope(|scope| {
        for payload in &payloads {
            let target = &target;
            scope.spawn(move || write_atomic(target, payload).expect("concurrent write"));
        }
    });

    let final_payload = fs::read(&target).expect("read final payload");
    assert!(payloads.iter().any(|payload| payload == &final_payload));

    let leftovers = atomic_temp_leftovers(&temp_path, "read temp dir");
    assert!(
        leftovers.is_empty(),
        "temporary files should not remain after concurrent writes"
    );
}

#[cfg(unix)]
#[test]
fn write_atomic_rejects_symlink_output() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let temp_path = canonical_temp_path(&temp_dir);
    let target_path = temp_path.join("target.norito");
    fs::write(&target_path, b"unchanged\n").expect("write target");
    let output_path = temp_path.join("index.norito");
    std::os::unix::fs::symlink(&target_path, &output_path).expect("create symlink");

    let err = write_atomic(&output_path, b"replace").expect_err("reject symlink output");
    let message = err.to_string();

    assert!(
        message.contains("must not be a symlink"),
        "unexpected error: {message}"
    );
    assert_eq!(fs::read(&target_path).expect("read target"), b"unchanged\n");
}

#[cfg(unix)]
#[test]
fn write_atomic_rejects_symlink_parent() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let temp_path = canonical_temp_path(&temp_dir);
    let real_dir = temp_path.join("real");
    fs::create_dir(&real_dir).expect("create real dir");
    let linked_dir = temp_path.join("linked");
    std::os::unix::fs::symlink(&real_dir, &linked_dir).expect("create symlink");
    let output_path = linked_dir.join("index.norito");

    let err = write_atomic(&output_path, b"replace").expect_err("reject symlink parent");
    let message = err.to_string();

    assert!(
        message.contains("parent") && message.contains("must not be a symlink"),
        "unexpected error: {message}"
    );
    assert!(
        !real_dir.join("index.norito").exists(),
        "symlink parent should not receive output"
    );
}

#[cfg(unix)]
#[test]
fn open_atomic_temp_file_rejects_preexisting_symlink() {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let temp_path = canonical_temp_path(&temp_dir);
    let target_path = temp_path.join("target.tmp");
    fs::write(&target_path, b"unchanged\n").expect("write target");
    let tmp_path = temp_path.join("index.norito.tmp");
    std::os::unix::fs::symlink(&target_path, &tmp_path).expect("create symlink");

    let err = open_atomic_temp_file(&tmp_path).expect_err("reject temp symlink");
    let message = err.to_string();

    assert!(
        message.contains("failed to create atomic temp"),
        "unexpected error: {message}"
    );
    assert_eq!(fs::read(&target_path).expect("read target"), b"unchanged\n");
}
