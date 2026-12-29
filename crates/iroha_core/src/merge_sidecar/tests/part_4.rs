#[test]
fn durable_lifecycle_v3_root_high_water_is_exact_monotonic_and_noop_stable() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let mut transport = durable_transport(temp.path(), limits);
    let (initial, marker) = read_lifecycle_pair(&transport);
    assert_eq!(initial.payload.root_generation, 1);
    assert_eq!(marker.version, LIFECYCLE_JOURNAL_VERSION_V3);
    assert!(marker.matches(&initial));
    let state_path = transport.lifecycle_journal_state_path_for_test();
    let root_path = transport.lifecycle_root_high_water_path_for_test();
    let initial_state_bytes = fs::read(&state_path).expect("read initial lifecycle state");
    let initial_root_bytes = fs::read(&root_path).expect("read initial lifecycle root");

    persist_lifecycle(&mut transport);
    assert_eq!(
        fs::read(&state_path).expect("reread no-op lifecycle state"),
        initial_state_bytes
    );
    assert_eq!(
        fs::read(&root_path).expect("reread no-op lifecycle root"),
        initial_root_bytes
    );
    drop(transport);

    let mut restarted = durable_transport(temp.path(), limits);
    assert_eq!(
        fs::read(&state_path).expect("read restarted lifecycle state"),
        initial_state_bytes
    );
    assert_eq!(
        fs::read(&root_path).expect("read restarted lifecycle root"),
        initial_root_bytes
    );

    let (_, _requester, _, request, now) = start_session(1, 1);
    let _responder = request.responder.clone();
    admit_materialize(&mut restarted, &request, None, now);
    let (advanced, advanced_marker) = read_lifecycle_pair(&restarted);
    assert_eq!(advanced.payload.root_generation, 2);
    assert!(advanced_marker.matches(&advanced));
    let advanced_state_path = restarted.lifecycle_journal_state_path_for_test();
    assert_ne!(
        advanced_state_path, state_path,
        "successive generations alternate immutable state slots"
    );
    let advanced_state_bytes =
        fs::read(&advanced_state_path).expect("read advanced lifecycle state");
    let advanced_root_bytes = fs::read(&root_path).expect("read advanced lifecycle root");
    persist_lifecycle(&mut restarted);
    assert_eq!(
        fs::read(&advanced_state_path).expect("reread advanced lifecycle state"),
        advanced_state_bytes
    );
    assert_eq!(
        fs::read(&root_path).expect("reread advanced lifecycle root"),
        advanced_root_bytes
    );
}

#[test]
fn durable_lifecycle_v3_bootstrap_recovers_first_commit_and_rejects_missing_roots() {
    let limits = MergeSidecarLimits::defaults();

    {
        let temp = tempfile::tempdir().expect("temp dir");
        let fixture = MergeSidecarTransport::with_limits(DEFAULT_REPLY_SOURCE_CAPACITY, limits)
            .expect("construct an empty first-commit projection");
        let (mut journal, restored) = MergeSidecarLifecycleJournal::open(
            temp.path(),
            fixture
                .lifecycle_protocol_max_snapshot_bytes()
                .expect("derive lifecycle snapshot bound"),
        )
        .expect("publish the durable bootstrap sentinel");
        assert!(restored.is_none());
        let bootstrap = journal
            .decode_root_high_water(&journal.root_high_water_path())
            .expect("decode the bootstrap sentinel");
        assert!(bootstrap.is_bootstrap());
        let candidate = lifecycle_snapshot(&fixture);
        journal.fail_after_state_replace_before_directory_sync = true;
        assert!(matches!(
            journal.persist_next(candidate),
            Err(MergeSidecarError::LifecycleJournal(ref error))
                if error.contains("state replacement but before directory synchronization")
        ));
        let state_path = journal.state_path_for_generation(1);
        let candidate = journal
            .decode_snapshot(&state_path)
            .expect("state replacement leaves the complete first-generation candidate");
        let root_path = journal.root_high_water_path();
        let bootstrap_bytes = fs::read(&root_path).expect("read bootstrap root");
        drop(journal);

        let recovered = durable_transport(temp.path(), limits);
        let (snapshot, marker) = read_lifecycle_pair(&recovered);
        assert_eq!(snapshot, candidate);
        assert!(marker.matches(&snapshot));
        assert_ne!(
            fs::read(root_path).expect("read committed first-generation root"),
            bootstrap_bytes,
            "first-generation validation replaces the bootstrap commit point"
        );
        assert!(state_path.is_file());
    }

    {
        let temp = tempfile::tempdir().expect("temp dir");
        let transport = durable_transport(temp.path(), limits);
        let state_path = transport.lifecycle_journal_state_path_for_test();
        let root_path = transport.lifecycle_root_high_water_path_for_test();
        let state_bytes = fs::read(&state_path).expect("read committed generation-one state");
        drop(transport);
        fs::remove_file(&root_path).expect("delete the committed root");
        assert_durable_lifecycle_error(
            temp.path(),
            limits,
            "directory survived without its root high-water",
        );
        assert_eq!(
            fs::read(state_path).expect("missing-root rejection preserves committed state"),
            state_bytes
        );
        assert!(!root_path.exists());
    }

    {
        let temp = tempfile::tempdir().expect("temp dir");
        fs::create_dir(temp.path().join(LIFECYCLE_JOURNAL_DIR))
            .expect("install an ambiguous rootless lifecycle directory");
        assert_durable_lifecycle_error(
            temp.path(),
            limits,
            "directory survived without its root high-water",
        );
        assert!(
            temp.path().join(LIFECYCLE_JOURNAL_DIR).is_dir(),
            "rootless directory remains for operator inspection"
        );
    }

    {
        let temp = tempfile::tempdir().expect("temp dir");
        let fixture = MergeSidecarTransport::with_limits(DEFAULT_REPLY_SOURCE_CAPACITY, limits)
            .expect("construct bootstrap-only fixture");
        let (journal, restored) = MergeSidecarLifecycleJournal::open(
            temp.path(),
            fixture
                .lifecycle_protocol_max_snapshot_bytes()
                .expect("derive lifecycle snapshot bound"),
        )
        .expect("publish bootstrap sentinel and directory");
        assert!(restored.is_none());
        let root_path = journal.root_high_water_path();
        let bootstrap_bytes = fs::read(&root_path).expect("read bootstrap sentinel");
        let directory = journal.directory.clone();
        drop(journal);
        fs::remove_dir(&directory).expect("simulate crash before directory creation");
        let recovered = durable_transport(temp.path(), limits);
        assert_eq!(read_lifecycle_pair(&recovered).0.payload.root_generation, 1);
        assert_ne!(
            fs::read(root_path).expect("read initialized root"),
            bootstrap_bytes
        );
    }

    {
        let temp = tempfile::tempdir().expect("temp dir");
        let mut transport = durable_transport(temp.path(), limits);
        let (_, requester, _, request, now) = start_session(1, 1);
        let responder = request.responder.clone();
        transport
            .admit_server_request(&requester, &request, None, &responder, now)
            .expect("publish generation two");
        let root_path = transport.lifecycle_root_high_water_path_for_test();
        let directory = transport
            .lifecycle_journal_state_path_for_test()
            .parent()
            .expect("lifecycle state has a directory")
            .to_path_buf();
        drop(transport);
        fs::remove_file(root_path).expect("remove the non-initial root high-water");
        assert_durable_lifecycle_error(
            temp.path(),
            limits,
            "directory survived without its root high-water",
        );
        assert_eq!(
            fs::read_dir(directory)
                .expect("inspect retained alternating slots")
                .filter_map(Result::ok)
                .count(),
            1,
            "a completed commit retires its predecessor slot"
        );
    }

    {
        let temp = tempfile::tempdir().expect("temp dir");
        let transport = durable_transport(temp.path(), limits);
        let state_path = transport.lifecycle_journal_state_path_for_test();
        let directory = state_path
            .parent()
            .expect("lifecycle state has a directory")
            .to_path_buf();
        let root_path = transport.lifecycle_root_high_water_path_for_test();
        let root_bytes = fs::read(&root_path).expect("read retained root high-water");
        drop(transport);
        fs::remove_file(state_path).expect("remove lifecycle state");
        fs::remove_dir(directory).expect("remove empty lifecycle directory");
        assert_durable_lifecycle_error(
            temp.path(),
            limits,
            "committed lifecycle root high-water survived without",
        );
        assert_eq!(
            fs::read(root_path).expect("root survives rejected open"),
            root_bytes
        );
    }
}

#[cfg(windows)]
#[test]
fn durable_lifecycle_v3_rejects_windows_reparse_directory_before_noop_open() {
    let temp = tempfile::tempdir().expect("temp dir");
    let store_root = temp.path().join("store");
    let junction_target = temp.path().join("junction-target");
    fs::create_dir(&store_root).expect("create lifecycle store root");
    fs::create_dir(&junction_target).expect("create junction target");
    let lifecycle_junction = store_root.join(LIFECYCLE_JOURNAL_DIR);
    let output = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&lifecycle_junction)
        .arg(&junction_target)
        .output()
        .expect("invoke the Windows junction creator");
    assert!(
        output.status.success(),
        "create lifecycle junction: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let fixture = MergeSidecarTransport::with_limits(
        DEFAULT_REPLY_SOURCE_CAPACITY,
        MergeSidecarLimits::defaults(),
    )
    .expect("construct lifecycle geometry");
    let error = MergeSidecarLifecycleJournal::open(
        &store_root,
        fixture
            .lifecycle_protocol_max_snapshot_bytes()
            .expect("derive lifecycle snapshot bound"),
    )
    .expect_err("a Windows reparse directory cannot own lifecycle state");
    assert!(matches!(
        error,
        MergeSidecarError::LifecycleJournal(ref message)
            if message.contains("unsafe lifecycle journal directory")
    ));
    fs::remove_dir(&lifecycle_junction).expect("remove lifecycle junction");
}

#[test]
fn durable_lifecycle_v3_rejects_crossed_bootstrap_and_committed_root_shapes() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let transport = durable_transport(temp.path(), limits);
    let (snapshot, marker) = read_lifecycle_pair(&transport);
    let state_path = transport.lifecycle_journal_state_path_for_test();
    let state_bytes = fs::read(&state_path).expect("read committed state");
    let root_path = transport.lifecycle_root_high_water_path_for_test();
    let committed_hash = marker
        .snapshot_hash
        .expect("committed marker carries its snapshot hash");
    drop(transport);

    for malformed in [
        MergeSidecarLifecycleRootHighWaterV3 {
            version: LIFECYCLE_JOURNAL_VERSION_V3,
            root_generation: snapshot.payload.root_generation,
            snapshot_hash: None,
        },
        MergeSidecarLifecycleRootHighWaterV3 {
            version: LIFECYCLE_JOURNAL_VERSION_V3,
            root_generation: 0,
            snapshot_hash: Some(committed_hash),
        },
    ] {
        fs::write(
            &root_path,
            norito::to_bytes(&malformed).expect("encode malformed root shape"),
        )
        .expect("install malformed root shape");
        assert_durable_lifecycle_error(temp.path(), limits, "malformed lifecycle root high-water");
        assert_eq!(
            fs::read(&state_path).expect("malformed root rejection preserves state"),
            state_bytes
        );
    }
}

#[test]
fn durable_lifecycle_v3_recovers_regular_temps_and_rejects_unsafe_artifacts() {
    let limits = MergeSidecarLimits::defaults();
    for root_temp in [false, true] {
        let temp = tempfile::tempdir().expect("temp dir");
        let transport = durable_transport(temp.path(), limits);
        let journal = transport
            .lifecycle_journal
            .as_ref()
            .expect("durable fixture owns its journal");
        let artifact = if root_temp {
            journal.root_high_water_temp_path()
        } else {
            journal.temp_path()
        };
        let state_path = journal.state_path();
        let root_path = journal.root_high_water_path();
        let state_bytes = fs::read(&state_path).expect("read committed state");
        let root_bytes = fs::read(&root_path).expect("read committed root");
        let bytes = b"incomplete lifecycle commit";
        drop(transport);
        fs::write(&artifact, bytes).expect("install an incomplete regular temp file");
        durable_transport(temp.path(), limits);
        assert!(
            !artifact.exists(),
            "recovery removes only the known regular temp artifact"
        );
        assert_eq!(
            fs::read(state_path).expect("reread committed state"),
            state_bytes
        );
        assert_eq!(
            fs::read(root_path).expect("reread committed root"),
            root_bytes
        );
    }

    for root_temp in [false, true] {
        let temp = tempfile::tempdir().expect("temp dir");
        let transport = durable_transport(temp.path(), limits);
        let journal = transport
            .lifecycle_journal
            .as_ref()
            .expect("durable fixture owns its journal");
        let artifact = if root_temp {
            journal.root_high_water_temp_path()
        } else {
            journal.temp_path()
        };
        let expected = if root_temp {
            "root high-water temp"
        } else {
            "state temp"
        };
        drop(transport);
        fs::create_dir(&artifact).expect("install an unsafe temp directory");
        assert_durable_lifecycle_error(temp.path(), limits, expected);
        assert!(artifact.is_dir(), "unsafe temp is never removed implicitly");
    }

    let temp = tempfile::tempdir().expect("temp dir");
    let transport = durable_transport(temp.path(), limits);
    let unknown = transport
        .lifecycle_journal_state_path_for_test()
        .with_file_name("untrusted.norito");
    drop(transport);
    fs::write(&unknown, b"unknown").expect("install unknown lifecycle artifact");
    assert_durable_lifecycle_error(
        temp.path(),
        limits,
        "unknown artifact in V3 lifecycle directory",
    );
    assert_eq!(
        fs::read(&unknown).expect("unknown artifact remains for operator inspection"),
        b"unknown"
    );

    let temp = tempfile::tempdir().expect("temp dir");
    let transport = durable_transport(temp.path(), limits);
    let journal = transport
        .lifecycle_journal
        .as_ref()
        .expect("durable fixture owns its journal");
    let committed_generation = journal
        .committed
        .as_ref()
        .expect("initialized fixture has a committed root")
        .root_generation;
    let inactive = journal.state_path_for_generation(committed_generation ^ 1);
    let state_temp = journal.temp_path();
    let root_temp = journal.root_high_water_temp_path();
    let state_temp_bytes = b"regular state temp retained for inspection";
    let root_temp_bytes = b"regular root temp retained for inspection";
    drop(transport);
    fs::write(&state_temp, state_temp_bytes).expect("install regular state temp");
    fs::write(&root_temp, root_temp_bytes).expect("install regular root temp");
    fs::create_dir(&inactive).expect("install unsafe inactive-slot directory");
    assert_durable_lifecycle_error(temp.path(), limits, "uncommitted state slot");
    assert_eq!(
        fs::read(&state_temp).expect("inactive-slot rejection preserves state temp"),
        state_temp_bytes
    );
    assert_eq!(
        fs::read(&root_temp).expect("inactive-slot rejection preserves root temp"),
        root_temp_bytes
    );
    assert!(
        inactive.is_dir(),
        "unsafe inactive slot remains for operator inspection"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().expect("temp dir");
        let direct = temp.path().join("direct.norito");
        let alias = temp.path().join("alias.norito");
        fs::write(&direct, b"direct lifecycle bytes").expect("write direct artifact");
        symlink(&direct, &alias).expect("create lifecycle symlink");
        assert!(
            open_lifecycle_regular(&alias, "test alias").is_err(),
            "the no-follow open cannot acquire a symlink target"
        );
        assert!(matches!(
            MergeSidecarLifecycleJournal::read_bounded_regular(
                &alias,
                1024,
                "test alias",
            ),
            Err(MergeSidecarError::LifecycleJournal(ref error))
                if error.contains("unsafe lifecycle test alias artifact")
        ));

        fs::remove_file(&alias).expect("remove lifecycle symlink");
        fs::hard_link(&direct, &alias).expect("create lifecycle hard link");
        assert!(matches!(
            MergeSidecarLifecycleJournal::read_bounded_regular(
                &direct,
                1024,
                "test hard link",
            ),
            Err(MergeSidecarError::LifecycleJournal(ref error))
                if error.contains("unsafe lifecycle test hard link artifact")
        ));
        fs::remove_file(&alias).expect("restore single-link lifecycle artifact");

        let opened =
            open_lifecycle_regular(&direct, "test replacement").expect("open direct artifact");
        let replacement = temp.path().join("replacement.norito");
        fs::write(&replacement, b"replacement lifecycle bytes")
            .expect("write replacement artifact");
        fs::rename(&replacement, &direct)
            .expect("atomically replace the lifecycle path behind its open handle");
        assert!(matches!(
            verify_open_lifecycle_regular(&direct, &opened, "test replacement"),
            Err(MergeSidecarError::LifecycleJournal(ref error))
                if error.contains("changed identity")
        ));
    }
}

#[test]
fn durable_lifecycle_v3_validates_semantics_before_retiring_crash_artifacts() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let transport = durable_transport(temp.path(), limits);
    let journal = transport
        .lifecycle_journal
        .as_ref()
        .expect("durable fixture owns its journal");
    let active_path = journal.state_path();
    let committed_generation = journal
        .committed
        .as_ref()
        .expect("initialized fixture has a committed root")
        .root_generation;
    let inactive_path = journal.state_path_for_generation(committed_generation ^ 1);
    let state_temp = journal.temp_path();
    let root_path = journal.root_high_water_path();
    let root_temp = journal.root_high_water_temp_path();
    let valid_state_bytes = fs::read(&active_path).expect("read valid lifecycle state");
    let valid_root_bytes = fs::read(&root_path).expect("read valid lifecycle root");
    let mut invalid_payload = read_lifecycle_pair(&transport).0.payload;
    invalid_payload
        .request_streams
        .push(RequestStreamLifecycleV3 {
            responder: peer(b"semantically invalid durable responder"),
            service_generation: CertifiedMergeSidecarServiceGenerationV1::INITIAL,
            stream_epoch: stream_epoch(1),
            next_sequence: 0,
            closed_through: 0,
            acknowledged_through: 0,
        });
    let invalid = MergeSidecarLifecycleSnapshotV3::new(invalid_payload);
    let invalid_state_bytes =
        norito::to_bytes(&invalid).expect("encode self-consistent invalid state");
    let invalid_root_bytes = norito::to_bytes(&MergeSidecarLifecycleRootHighWaterV3::new(&invalid))
        .expect("encode root for self-consistent invalid state");
    let inactive_bytes = b"retained predecessor for operator recovery";
    let state_temp_bytes = b"retained incomplete state temp";
    let root_temp_bytes = b"retained incomplete root temp";
    drop(transport);

    fs::write(&active_path, &invalid_state_bytes).expect("install invalid selected state");
    fs::write(&root_path, &invalid_root_bytes).expect("install its matching root");
    fs::write(&inactive_path, inactive_bytes).expect("install inactive predecessor");
    fs::write(&state_temp, state_temp_bytes).expect("install regular state temp");
    fs::write(&root_temp, root_temp_bytes).expect("install regular root temp");
    assert_durable_lifecycle_error(temp.path(), limits, "request stream lifecycle regressed");
    for (path, expected) in [
        (&active_path, invalid_state_bytes.as_slice()),
        (&root_path, invalid_root_bytes.as_slice()),
        (&inactive_path, inactive_bytes.as_slice()),
        (&state_temp, state_temp_bytes.as_slice()),
        (&root_temp, root_temp_bytes.as_slice()),
    ] {
        assert_eq!(
            fs::read(path).expect("failed validation preserves every artifact"),
            expected
        );
    }

    fs::write(&active_path, &valid_state_bytes).expect("restore valid selected state");
    fs::write(&root_path, &valid_root_bytes).expect("restore its matching root");
    let recovered = durable_transport(temp.path(), limits);
    assert_eq!(
        fs::read(recovered.lifecycle_journal_state_path_for_test())
            .expect("reread selected valid state"),
        valid_state_bytes
    );
    assert_eq!(
        fs::read(recovered.lifecycle_root_high_water_path_for_test())
            .expect("reread selected valid root"),
        valid_root_bytes
    );
    assert!(!inactive_path.exists());
    assert!(!state_temp.exists());
    assert!(!root_temp.exists());
}

#[test]
fn durable_lifecycle_v3_rejects_split_generations_and_rehashed_state() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let mut transport = durable_transport(temp.path(), limits);
    let journal = transport
        .lifecycle_journal
        .as_ref()
        .expect("durable fixture owns its journal");
    let state_path_generation_one = journal.state_path();
    let root_path = journal.root_high_water_path();
    let state_generation_one =
        fs::read(&state_path_generation_one).expect("read generation-one state");
    let root_generation_one = fs::read(&root_path).expect("read generation-one root");
    let snapshot_generation_one = journal
        .decode_snapshot(&state_path_generation_one)
        .expect("decode generation-one state");

    let (_, requester, _, request, now) = start_session(1, 1);
    let responder = request.responder.clone();
    transport
        .admit_server_request(&requester, &request, None, &responder, now)
        .expect("commit generation-two state");
    let state_path_generation_two = transport.lifecycle_journal_state_path_for_test();
    assert_ne!(state_path_generation_one, state_path_generation_two);
    let state_generation_two =
        fs::read(&state_path_generation_two).expect("read generation-two state");
    let root_generation_two = fs::read(&root_path).expect("read generation-two root");
    drop(transport);

    fs::write(&state_path_generation_two, &state_generation_one).expect("install old state");
    fs::write(&root_path, &root_generation_two).expect("retain new root");
    assert_durable_lifecycle_error(temp.path(), limits, "generation/hash mismatch");

    fs::write(&state_path_generation_one, &state_generation_two).expect("install new state");
    fs::write(&root_path, &root_generation_one).expect("install old root");
    assert_durable_lifecycle_error(temp.path(), limits, "generation/hash mismatch");

    let mut rehashed = snapshot_generation_one;
    rehashed.payload.next_stream_epoch = rehashed
        .payload
        .next_stream_epoch
        .checked_add(1)
        .expect("test stream epoch remains representable");
    rehashed.payload_hash = HashOf::new(&rehashed.payload);
    fs::write(
        &state_path_generation_one,
        norito::to_bytes(&rehashed).expect("encode rehashed state"),
    )
    .expect("install independently rehashed state");
    fs::write(&root_path, root_generation_one).expect("retain original root commitment");
    assert_durable_lifecycle_error(temp.path(), limits, "generation/hash mismatch");
}

#[test]
fn durable_lifecycle_v3_generation_exhaustion_precedes_close_mutation() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let (_, requester, _, request, now) = start_session(1, 1);
    let responder = request.responder.clone();
    let close = close_for_request(&request);
    let mut transport = durable_transport(temp.path(), limits);
    transport
        .admit_server_request(&requester, &request, None, &responder, now)
        .expect("persist one responder occurrence");
    let mut maximum = read_lifecycle_pair(&transport).0;
    maximum.payload.root_generation = u64::MAX;
    install_lifecycle_pair(
        transport
            .lifecycle_journal
            .as_ref()
            .expect("durable fixture owns its journal"),
        maximum,
    );
    let state_path = transport
        .lifecycle_journal
        .as_ref()
        .expect("durable fixture owns its journal")
        .state_path_for_generation(u64::MAX);
    let root_path = transport.lifecycle_root_high_water_path_for_test();
    let maximum_state_bytes = fs::read(&state_path).expect("read maximum-generation state");
    let maximum_root_bytes = fs::read(&root_path).expect("read maximum-generation root");
    drop(transport);

    let mut restarted = durable_transport(temp.path(), limits);
    persist_lifecycle(&mut restarted);
    let before = lifecycle_snapshot(&restarted);
    assert!(matches!(
        restarted.admit_server_close(&requester, &close, None, &responder),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("root generation exhausted")
    ));
    assert_eq!(lifecycle_snapshot(&restarted), before);
    assert_eq!(
        fs::read(&state_path).expect("reread maximum-generation state"),
        maximum_state_bytes
    );
    assert_eq!(
        fs::read(&root_path).expect("reread maximum-generation root"),
        maximum_root_bytes
    );
    assert!(matches!(
        restarted.admit_server_close(&requester, &close, None, &responder),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("requires process restart")
    ));
}

#[test]
fn durable_lifecycle_v3_generation_exhaustion_precedes_writer_flush_cas() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let (_, requester, _, request, now) = start_session(1, 1);
    let _responder = request.responder.clone();
    let hub = peer(b"maximum-generation flush hub");
    let mut routes =
        NetworkReplyRouteTestFixture::with_source_capacity(hub, DEFAULT_REPLY_SOURCE_CAPACITY);
    let route = routes.mint(requester.clone());
    let mut transport = durable_transport(temp.path(), limits);
    admit_materialize(&mut transport, &request, Some(&route), now);
    enqueue_test_response(
        &mut transport,
        request.clone(),
        Some(route),
        vec![0xA5],
        now,
    );
    let post = drain_one_durable(&mut transport, now);
    let admission = reply_chunk_admission(&post);

    let mut maximum = read_lifecycle_pair(&transport).0;
    maximum.payload.root_generation = u64::MAX;
    let marker = install_lifecycle_pair(
        transport
            .lifecycle_journal
            .as_ref()
            .expect("durable fixture owns its journal"),
        maximum,
    );
    transport
        .lifecycle_journal
        .as_mut()
        .expect("durable fixture owns its journal")
        .committed = Some(marker);
    let before = lifecycle_snapshot(&transport);
    let key = (requester.clone(), request.request_id);
    let source = ServerRequestSource::Authenticated(
        post.reply_route
            .as_ref()
            .expect("response retains its exact route")
            .source_key(),
    );
    let pending_before = transport.server_request_gates[&key].attempts[&source].clone();

    assert!(matches!(
        transport.acknowledge_outbound_chunk(&admission, now),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("root generation exhausted")
    ));
    assert_eq!(lifecycle_snapshot(&transport), before);
    let pending_after = &transport.server_request_gates[&key].attempts[&source];
    assert_eq!(pending_after.cursor, pending_before.cursor);
    assert_eq!(
        pending_after.pending_flush_chunk,
        pending_before.pending_flush_chunk
    );
    assert!(
        admission.flush_identity.claim_writer_flush_once(),
        "generation preflight must fail before claiming the writer-flush CAS"
    );
}

#[test]
fn durable_lifecycle_v3_recovers_predecessor_before_state_directory_sync() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let mut transport = durable_transport(temp.path(), limits);
    let (_, requester, _, request, now) = start_session(1, 1);
    let responder = request.responder.clone();
    transport
        .admit_server_request(&requester, &request, None, &responder, now)
        .expect("persist active predecessor ownership");
    let predecessor = lifecycle_snapshot(&transport);
    let root_path = transport.lifecycle_root_high_water_path_for_test();
    let predecessor_root = fs::read(&root_path).expect("read predecessor root");
    let successor_generation = predecessor
        .payload
        .root_generation
        .checked_add(1)
        .expect("test generation remains representable");
    let abandoned_successor_path = transport
        .lifecycle_journal
        .as_ref()
        .expect("durable transport owns its journal")
        .state_path_for_generation(successor_generation);
    transport.fail_after_lifecycle_state_replace_before_sync_for_test();
    let changed_roster = vec![peer(b"pre-state-sync successor roster")];
    let changed_digest = canonical_merge_sidecar_roster_digest(&changed_roster);
    assert!(matches!(
        transport.transition_server_service_generation_after_exact_output_fence(
            changed_roster.len(),
            changed_digest,
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("state replacement but before directory synchronization")
    ));
    assert_eq!(lifecycle_snapshot(&transport), predecessor);
    assert_eq!(
        fs::read(&root_path).expect("reread predecessor root"),
        predecessor_root
    );
    assert!(abandoned_successor_path.is_file());
    drop(transport);

    let recovered = durable_transport(temp.path(), limits);
    assert_eq!(lifecycle_snapshot(&recovered), predecessor);
    assert!(
        !abandoned_successor_path.exists(),
        "startup cleans the unselected slot only after cementing the selected pair"
    );
}

#[test]
fn durable_lifecycle_v3_recovers_predecessor_between_state_and_root_publication() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let mut transport = durable_transport(temp.path(), limits);
    let (_, requester, _, request, now) = start_session(1, 1);
    let responder = request.responder.clone();
    transport
        .admit_server_request(&requester, &request, None, &responder, now)
        .expect("persist active predecessor ownership");
    let before = lifecycle_snapshot(&transport);
    let root_path = transport.lifecycle_root_high_water_path_for_test();
    let predecessor_root = fs::read(&root_path).expect("read predecessor root high-water");
    transport.fail_after_lifecycle_state_publish_for_test();
    let changed_roster = vec![peer(b"split publication successor roster")];
    let changed_digest = canonical_merge_sidecar_roster_digest(&changed_roster);
    assert!(matches!(
        transport.transition_server_service_generation_after_exact_output_fence(
            changed_roster.len(),
            changed_digest.clone(),
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("after lifecycle state publication")
    ));
    assert_eq!(
        lifecycle_snapshot(&transport),
        before,
        "projection-first rollover cannot publish successor memory on failure"
    );
    assert_eq!(
        fs::read(&root_path).expect("reread predecessor root high-water"),
        predecessor_root,
        "the independent root still commits the predecessor"
    );
    let journal = transport
        .lifecycle_journal
        .as_ref()
        .expect("failed transport retains its journal");
    let successor_generation = before
        .payload
        .root_generation
        .checked_add(1)
        .expect("test generation remains representable");
    let successor_state = journal
        .decode_snapshot(&journal.state_path_for_generation(successor_generation))
        .expect("the successor state was atomically published");
    let predecessor_marker = journal
        .decode_root_high_water(&root_path)
        .expect("the predecessor marker remains canonical");
    assert!(!predecessor_marker.matches(&successor_state));
    assert_eq!(
        journal
            .load()
            .expect("the old root selects the predecessor slot")
            .expect("the predecessor remains committed"),
        before
    );
    assert!(matches!(
        transport.persist_lifecycle_state(),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("requires process restart")
    ));
    drop(transport);

    let mut recovered = durable_transport(temp.path(), limits);
    assert_eq!(lifecycle_snapshot(&recovered), before);
    assert_eq!(recovered.server_request_gates.len(), 1);
    recovered
        .transition_server_service_generation_after_exact_output_fence(
            changed_roster.len(),
            changed_digest,
        )
        .expect("a later complete commit overwrites the abandoned successor slot");
    let committed = lifecycle_snapshot(&recovered);
    assert_eq!(committed.payload.root_generation, successor_generation);
    assert_eq!(
        committed.payload.server_service_generation,
        service_generation(2)
    );
    assert!(read_lifecycle_pair(&recovered).1.matches(&committed));
}

#[test]
fn durable_lifecycle_v3_resyncs_replaced_root_before_predecessor_cleanup() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let mut transport = durable_transport(temp.path(), limits);
    let (_, requester, _, request, now) = start_session(1, 1);
    let responder = request.responder.clone();
    transport
        .admit_server_request(&requester, &request, None, &responder, now)
        .expect("persist active predecessor ownership");
    let predecessor = lifecycle_snapshot(&transport);
    let predecessor_path = transport.lifecycle_journal_state_path_for_test();
    let successor_generation = predecessor
        .payload
        .root_generation
        .checked_add(1)
        .expect("test generation remains representable");
    let successor_path = transport
        .lifecycle_journal
        .as_ref()
        .expect("durable transport owns its journal")
        .state_path_for_generation(successor_generation);
    transport.fail_after_lifecycle_root_replace_before_sync_for_test();
    let changed_roster = vec![peer(b"unsynchronized root successor roster")];
    let changed_digest = canonical_merge_sidecar_roster_digest(&changed_roster);
    assert!(matches!(
        transport.transition_server_service_generation_after_exact_output_fence(
            changed_roster.len(),
            changed_digest.clone(),
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("root replacement but before store synchronization")
    ));
    assert_eq!(
        lifecycle_snapshot(&transport),
        predecessor,
        "a failed durable call cannot publish successor memory"
    );
    assert!(predecessor_path.is_file());
    assert!(successor_path.is_file());
    drop(transport);

    let recovered = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        DEFAULT_REPLY_SOURCE_CAPACITY,
        limits,
        changed_roster.len(),
        changed_digest.clone(),
    )
    .expect("startup cements the selected root before cleaning its predecessor");
    let successor = lifecycle_snapshot(&recovered);
    assert_eq!(successor.payload.root_generation, successor_generation);
    assert_eq!(
        successor.payload.server_service_generation,
        service_generation(2)
    );
    assert!(successor.payload.server_streams.is_empty());
    assert!(successor.payload.server_request_gates.is_empty());
    assert!(
        !predecessor_path.exists(),
        "predecessor cleanup occurs only after startup resynchronizes the selected pair"
    );
    assert!(successor_path.is_file());
    drop(recovered);

    let reopened = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        DEFAULT_REPLY_SOURCE_CAPACITY,
        limits,
        changed_roster.len(),
        changed_digest,
    )
    .expect("the cleaned successor pair survives a second restart");
    assert_eq!(lifecycle_snapshot(&reopened), successor);
}

#[test]
fn durable_lifecycle_v3_recovers_successor_after_root_publication() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let mut transport = durable_transport(temp.path(), limits);
    let (_, requester, _, request, now) = start_session(1, 1);
    let responder = request.responder.clone();
    transport
        .admit_server_request(&requester, &request, None, &responder, now)
        .expect("persist active predecessor ownership");
    let predecessor = lifecycle_snapshot(&transport);
    transport.fail_after_lifecycle_root_publish_for_test();
    let changed_roster = vec![peer(b"post-root-publication successor roster")];
    let changed_digest = canonical_merge_sidecar_roster_digest(&changed_roster);
    assert!(matches!(
        transport.transition_server_service_generation_after_exact_output_fence(
            changed_roster.len(),
            changed_digest.clone(),
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("after lifecycle root publication")
    ));
    assert_eq!(
        lifecycle_snapshot(&transport),
        predecessor,
        "memory cannot publish a successor after the durable call reports failure"
    );
    assert!(matches!(
        transport
            .lifecycle_journal
            .as_ref()
            .expect("failed transport retains its journal")
            .load(),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("changed outside the live journal")
    ));
    drop(transport);

    let recovered = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        DEFAULT_REPLY_SOURCE_CAPACITY,
        limits,
        changed_roster.len(),
        changed_digest,
    )
    .expect("restart follows the durable successor root");
    let successor = lifecycle_snapshot(&recovered);
    assert_eq!(
        successor.payload.root_generation,
        predecessor
            .payload
            .root_generation
            .checked_add(1)
            .expect("test generation remains representable")
    );
    assert_eq!(
        successor.payload.server_service_generation,
        service_generation(2)
    );
    assert!(successor.payload.server_streams.is_empty());
    assert!(successor.payload.server_request_gates.is_empty());
    assert!(recovered.pending_server_closures.is_empty());
    assert!(read_lifecycle_pair(&recovered).1.matches(&successor));
}

#[test]
fn durable_lifecycle_v3_rejects_missing_state_with_surviving_root_high_water() {
    let temp = tempfile::tempdir().expect("temp dir");
    let limits = MergeSidecarLimits::defaults();
    let transport = durable_transport(temp.path(), limits);
    let journal = transport
        .lifecycle_journal
        .as_ref()
        .expect("durable transport owns its lifecycle journal");
    fs::remove_file(journal.state_path()).expect("remove only the lifecycle state");
    drop(transport);

    assert_durable_lifecycle_error(temp.path(), limits, "not both present");
}

#[test]
fn durable_lifecycle_rejects_regressed_duplicate_and_cross_epoch_state() {
    let now = Instant::now();
    let responder_a = peer(b"durable epoch responder A");
    let responder_b = peer(b"durable epoch responder B");
    let mut requester = MergeSidecarTransport::new();
    requester
        .allocate_request_sequence(&responder_a)
        .expect("allocate first durable epoch");
    requester
        .allocate_request_sequence(&responder_b)
        .expect("allocate second durable epoch");
    let snapshot = lifecycle_snapshot(&requester);

    let mut regressed_counter = snapshot.payload.clone();
    regressed_counter.next_stream_epoch = 0;
    let mut restore_target = MergeSidecarTransport::new();
    assert!(matches!(
        restore_target.restore_lifecycle_snapshot(
            MergeSidecarLifecycleSnapshotV3::new(regressed_counter),
            now,
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("request stream lifecycle regressed")
    ));

    let mut duplicate_epoch = snapshot.payload;
    let first_epoch = duplicate_epoch.request_streams[0].stream_epoch;
    duplicate_epoch.request_streams[1].stream_epoch = first_epoch;
    assert!(matches!(
        restore_target.restore_lifecycle_snapshot(
            MergeSidecarLifecycleSnapshotV3::new(duplicate_epoch),
            now,
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("request stream lifecycle regressed")
    ));

    let (_, _server_requester, _, request, _) = start_session(1, 3);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, None, now);
    enqueue_test_response(&mut server, request.clone(), None, vec![0xC1], now);
    assert_eq!(server.drain_outbound_chunks(1, now).len(), 1);
    let server_snapshot = lifecycle_snapshot(&server);

    let mut gate_epoch_mismatch = server_snapshot.payload.clone();
    gate_epoch_mismatch.server_request_gates[0].stream_epoch =
        successor_stream_epoch(request.stream_epoch);
    assert!(matches!(
        restore_target.restore_lifecycle_snapshot(
            MergeSidecarLifecycleSnapshotV3::new(gate_epoch_mismatch),
            now,
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("invalid durable server request gate")
    ));

    let mut marker_epoch_mismatch = server_snapshot.payload;
    marker_epoch_mismatch.server_request_gates[0].attempts[0]
        .pending_flush_chunk
        .as_mut()
        .expect("drained response retains a durable pending marker")
        .stream_epoch = successor_stream_epoch(request.stream_epoch);
    assert!(matches!(
        restore_target.restore_lifecycle_snapshot(
            MergeSidecarLifecycleSnapshotV3::new(marker_epoch_mismatch),
            now,
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("durable pending chunk differs")
    ));
}

#[test]
fn durable_lifecycle_rejects_source_geometry_and_pending_marker_corruption() {
    let (_, requester, _, request, now) = start_session(MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1, 1);
    let hub = peer(b"durable corruption authenticated hub");
    let mut routes = NetworkReplyRouteTestFixture::new(hub);
    let route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route),
        vec![0xC2; MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1],
        now,
    );
    assert_eq!(server.drain_outbound_chunks(1, now).len(), 1);
    let baseline = lifecycle_snapshot(&server).payload;

    let restore_error = |payload: MergeSidecarLifecyclePayloadV3| {
        let mut target = MergeSidecarTransport::new();
        target
            .restore_lifecycle_snapshot(MergeSidecarLifecycleSnapshotV3::new(payload), now)
            .expect_err("corrupt lifecycle state must fail closed")
            .to_string()
    };

    let mut excess_attempts = baseline.clone();
    let gate = &mut excess_attempts.server_request_gates[0];
    let first_attempt = gate.attempts[0].clone();
    for index in 0..DEFAULT_REPLY_SOURCE_CAPACITY {
        let mut alternate = first_attempt.clone();
        alternate.source = DurableServerRequestSourceV3::Authenticated(peer(
            format!("excess durable source {index}").as_bytes(),
        ));
        gate.attempts.push(alternate);
    }
    assert!(
        restore_error(excess_attempts)
            .contains("durable server attempts exceed their source capacity")
    );

    let mut authenticated_without_capacity = baseline.clone();
    authenticated_without_capacity.server_request_gates[0].source_capacity = None;
    assert!(
        restore_error(authenticated_without_capacity)
            .contains("durable server source kind differs from its route geometry")
    );

    let mut synthetic_with_capacity = baseline.clone();
    synthetic_with_capacity.server_request_gates[0].attempts[0].source =
        DurableServerRequestSourceV3::Synthetic(requester.clone());
    assert!(
        restore_error(synthetic_with_capacity)
            .contains("durable server source kind differs from its route geometry")
    );

    let mut unaffiliated_synthetic = baseline.clone();
    unaffiliated_synthetic.server_request_gates[0].source_capacity = None;
    unaffiliated_synthetic.server_request_gates[0].attempts[0].source =
        DurableServerRequestSourceV3::Synthetic(peer(b"wrong durable synthetic requester"));
    assert!(
        restore_error(unaffiliated_synthetic)
            .contains("durable server source kind differs from its route geometry")
    );

    let mut terminal_with_pending = baseline.clone();
    terminal_with_pending.server_request_gates[0].attempts[0].cursor =
        DurableServerResponseCursorV3::Complete;
    assert!(
        restore_error(terminal_with_pending)
            .contains("terminal durable cursor retained an in-flight chunk")
    );

    let mut duplicate_occurrence = baseline.clone();
    let mut conflicting_gate = duplicate_occurrence.server_request_gates[0].clone();
    conflicting_gate.request.reference_digest =
        Hash::new(b"conflicting durable semantic occurrence");
    conflicting_gate.request.bind_canonical_request_id();
    conflicting_gate.request_id = conflicting_gate.request.request_id;
    conflicting_gate.request_hash = HashOf::new(&conflicting_gate.request);
    duplicate_occurrence
        .server_request_gates
        .push(conflicting_gate);
    assert!(
        restore_error(duplicate_occurrence)
            .contains("duplicate durable server semantic occurrence")
    );

    let mut unapplied_request_floor = baseline.clone();
    let gate = &mut unapplied_request_floor.server_request_gates[0];
    gate.request.semantic_sequence = semantic_sequence(2);
    gate.request.closed_through = 1;
    gate.request.bind_canonical_request_id();
    gate.request_id = gate.request.request_id;
    gate.request_hash = HashOf::new(&gate.request);
    gate.semantic_sequence = gate.request.semantic_sequence;
    unapplied_request_floor.server_streams[0].highest_sequence = 2;
    assert!(restore_error(unapplied_request_floor).contains("invalid durable server request gate"));

    let mut unsupported_high_water = baseline.clone();
    unsupported_high_water.server_streams[0].highest_sequence = 2;
    assert!(
        restore_error(unsupported_high_water)
            .contains("server stream high-water differs from durable request gates")
    );

    let mut wrong_chunk_count = baseline;
    wrong_chunk_count.server_request_gates[0].attempts[0]
        .pending_flush_chunk
        .as_mut()
        .expect("baseline retains one pending marker")
        .chunk_count += 1;
    assert!(
        restore_error(wrong_chunk_count)
            .contains("durable pending chunk differs from its request gate")
    );
}

#[test]
fn durable_lifecycle_rejects_legacy_stream_state_without_guessing_a_layout() {
    for legacy in LEGACY_LIFECYCLE_JOURNAL_DIRS {
        let temp = tempfile::tempdir().expect("temp dir");
        fs::create_dir(temp.path().join(legacy))
            .expect("create legacy lifecycle journal directory");
        assert!(matches!(
            MergeSidecarTransport::open_durable(
                temp.path(),
                DEFAULT_REPLY_SOURCE_CAPACITY,
                MergeSidecarLimits::defaults(),
            ),
            Err(MergeSidecarError::LifecycleJournal(ref error))
                if error.contains("unsupported legacy lifecycle journal")
        ));
        assert!(
            !temp.path().join(LIFECYCLE_JOURNAL_DIR).exists(),
            "V1/V2 state must be rejected before a V3 journal is created"
        );
    }
}

#[test]
fn durable_lifecycle_rejects_canonical_payload_with_stale_digest() {
    let temp = tempfile::tempdir().expect("temp dir");
    let now = Instant::now();
    let requester = peer(b"durable corrupt lifecycle requester");
    let mut transport = default_durable_transport(temp.path());
    transport
        .defer_block(
            HashOf::from_untyped_unchecked(Hash::new(b"durable corrupt lifecycle block")),
            2,
            0,
            reference(64, 1),
            &requester,
            1,
            now,
        )
        .expect("persist one semantic request")
        .expect("request has a holder");

    let journal = transport
        .lifecycle_journal
        .as_ref()
        .expect("durable transport owns its journal");
    let snapshot = journal
        .load()
        .expect("load valid lifecycle snapshot")
        .expect("snapshot exists");
    let mut snapshot = snapshot;
    snapshot.payload.request_streams[0].next_sequence = snapshot.payload.request_streams[0]
        .next_sequence
        .checked_add(1)
        .expect("test sequence remains representable");
    assert!(
        !snapshot.integrity_is_valid(),
        "the semantic mutation must leave the prior payload digest stale"
    );
    let canonical =
        norito::to_bytes(&snapshot).expect("mutated snapshot still has canonical Norito bytes");
    assert_eq!(
        norito::decode_from_bytes::<MergeSidecarLifecycleSnapshotV3>(&canonical)
            .expect("mutated canonical bytes remain structurally decodable"),
        snapshot
    );
    fs::write(journal.state_path(), canonical).expect("replace state with canonical corruption");
    drop(transport);

    assert!(matches!(
        MergeSidecarTransport::open_durable(
            temp.path(),
            DEFAULT_REPLY_SOURCE_CAPACITY,
            MergeSidecarLimits::defaults(),
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("payload digest mismatch")
    ));
}

#[test]
fn durable_responder_restart_preserves_same_hub_gate_budget() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (_, _, _, base_request, now) = start_session(1, 1);
    let local_peer = base_request.responder.clone();
    let hub_a = peer(b"durable gate budget hub a");
    let hub_b = peer(b"durable gate budget hub b");
    let origin = peer(b"durable gate budget origin");
    let mut first_actor = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let mut limits = MergeSidecarLimits::defaults();
    limits.inbound_sessions_per_peer = MAX_SERVER_REQUEST_GATES_PER_SOURCE + 1;
    let mut server = durable_transport(temp.path(), limits);

    for index in 0..MAX_SERVER_REQUEST_GATES_PER_SOURCE {
        let mut request = routed_server_request(
            &base_request,
            origin.clone(),
            format!("durable gate request {index}").as_bytes(),
            1,
        );
        request.semantic_sequence =
            semantic_sequence(u64::try_from(index + 1).expect("bounded gate sequence fits u64"));
        request.bind_canonical_request_id();
        let route = first_actor.mint_via(origin.clone(), hub_a.clone());
        server
            .admit_server_request(&origin, &request, Some(&route), &local_peer, now)
            .expect("admit one same-requester/same-hub gate before restart");
        persist_lifecycle(&mut server);
    }
    drop(server);

    let mut restarted = durable_transport(temp.path(), limits);
    let mut restarted_actor = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let mut fifth_request = routed_server_request(&base_request, origin.clone(), b"fifth", 1);
    fifth_request.semantic_sequence = semantic_sequence(
        u64::try_from(MAX_SERVER_REQUEST_GATES_PER_SOURCE + 1).expect("bounded fifth sequence"),
    );
    fifth_request.bind_canonical_request_id();
    let fifth_route = restarted_actor.mint_via(origin.clone(), hub_a.clone());
    assert!(matches!(
        restarted.admit_server_request(
            &origin,
            &fifth_request,
            Some(&fifth_route),
            &local_peer,
            now,
        ),
        Err(MergeSidecarError::Capacity("server request rate gate"))
    ));

    let independent_origin = peer(b"durable independent gate origin");
    let independent_request =
        routed_server_request(&base_request, independent_origin.clone(), b"independent", 1);
    let same_hub_route = restarted_actor.mint_via(independent_origin.clone(), hub_a.clone());
    assert!(matches!(
        restarted.admit_server_request(
            &independent_origin,
            &independent_request,
            Some(&same_hub_route),
            &local_peer,
            now,
        ),
        Err(MergeSidecarError::Capacity("server request rate gate"))
    ));
    let independent_route = restarted_actor.mint_via(independent_origin.clone(), hub_b.clone());
    restarted
        .admit_server_request(
            &independent_origin,
            &independent_request,
            Some(&independent_route),
            &local_peer,
            now,
        )
        .expect("an independent authenticated hub retains its gate corridor");
    let saturated_source = ServerRequestSource::Authenticated(same_hub_route.source_key());
    let independent_source = ServerRequestSource::Authenticated(independent_route.source_key());
    assert_eq!(
        restarted.source_gate_count(&saturated_source),
        MAX_SERVER_REQUEST_GATES_PER_SOURCE
    );
    assert_eq!(restarted.source_gate_count(&independent_source), 1);
    assert_eq!(
        independent_route.authenticated_source_peer(),
        &hub_b,
        "the admitted gate is charged to the shared authenticated hub"
    );
}

#[test]
fn durable_responder_restart_allows_new_source_while_recovered_source_is_offline() {
    let temp = tempfile::tempdir().expect("temp dir");
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 1);
    let hub_a = peer(b"durable offline source a");
    let hub_b = peer(b"durable responsive source b");
    let mut first_actor = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let route_a = first_actor.mint(requester.clone());
    let mut server = default_durable_transport(temp.path());
    admit_materialize(&mut server, &request, Some(&route_a), now);
    persist_lifecycle(&mut server);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route_a),
        vec![0xE5; len],
        now,
    );
    let first_a = drain_one(&mut server, now);
    assert!(acknowledge_reply_chunk(&mut server, &first_a, now));
    drop(server);

    let mut restarted = default_durable_transport(temp.path());
    let key = (requester.clone(), request.request_id);
    let recovered_a = ServerRequestSource::RecoveredAuthenticated(hub_a);
    assert_eq!(
        restarted.server_request_gates[&key].attempts[&recovered_a].cursor,
        ServerResponseCursor::Pending(1)
    );

    let mut restarted_actor = NetworkReplyRouteTestFixture::new(hub_b.clone());
    let route_b = restarted_actor.mint(requester.clone());
    admit_materialize(&mut restarted, &request, Some(&route_b), now);
    let source_b = ServerRequestSource::Authenticated(route_b.source_key());
    assert_eq!(
        restarted.server_request_gates[&key].attempts[&recovered_a].cursor,
        ServerResponseCursor::Pending(1)
    );
    assert_eq!(
        restarted.server_request_gates[&key].attempts[&source_b].cursor,
        ServerResponseCursor::Pending(0)
    );
    enqueue_test_response(
        &mut restarted,
        request,
        Some(route_b.clone()),
        vec![0xE5; len],
        now,
    );
    let first_b = drain_one(&mut restarted, now);
    assert!(matches!(
        &first_b,
        MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        } if route.same_delivery(&route_b)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 0)
    ));
    assert_eq!(
        restarted.server_request_gates[&key].attempts[&recovered_a].cursor,
        ServerResponseCursor::Pending(1),
        "source B materialization cannot reset offline source A"
    );
}

#[test]
fn durable_response_drain_persists_pending_identity_before_handoff() {
    let temp = tempfile::tempdir().expect("temp dir");
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 1);
    let hub = peer(b"durable pending response hub");
    let mut first_actor = NetworkReplyRouteTestFixture::new(hub.clone());
    let route = first_actor.mint(requester.clone());
    let mut server = default_durable_transport(temp.path());
    admit_materialize(&mut server, &request, Some(&route), now);
    persist_lifecycle(&mut server);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route),
        vec![0xA7; len],
        now,
    );
    assert!(
        server.outbound_drain_requires_lifecycle_commit(1),
        "the first handoff must publish its exact pending identity"
    );
    let first = drain_one_durable(&mut server, now);
    let pending = ServerPendingChunkIdentity::from_message(&first.message)
        .expect("response post has a pending chunk identity");
    drop(server);

    let mut restarted = default_durable_transport(temp.path());
    let key = (requester.clone(), request.request_id);
    let recovered_source = ServerRequestSource::RecoveredAuthenticated(hub.clone());
    let recovered = &restarted.server_request_gates[&key].attempts[&recovered_source];
    assert_eq!(recovered.cursor, ServerResponseCursor::Pending(0));
    assert_eq!(recovered.pending_flush_chunk.as_ref(), Some(&pending));

    let mut restarted_actor = NetworkReplyRouteTestFixture::new(hub);
    let rebound = restarted_actor.mint(requester.clone());
    admit_materialize(&mut restarted, &request, Some(&rebound), now);
    persist_lifecycle(&mut restarted);
    enqueue_test_response(&mut restarted, request, Some(rebound), vec![0xA7; len], now);
    assert!(
        !restarted.outbound_drain_requires_lifecycle_commit(1),
        "an exact retry of the already-published pending identity is a journal no-op"
    );
    let retried = drain_one_durable(&mut restarted, now);
    assert_eq!(
        ServerPendingChunkIdentity::from_message(&retried.message),
        Some(pending),
        "restart may retry only the exact durably retained chunk identity"
    );
}

#[test]
fn durable_responder_restart_preserves_terminal_source_cursor_and_rebinds_capability() {
    let temp = tempfile::tempdir().expect("temp dir");
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 1);
    let local_peer = request.responder.clone();
    let hub = peer(b"durable responder hub");
    let mut first_actor = NetworkReplyRouteTestFixture::new(hub.clone());
    let route = first_actor.mint(requester.clone());
    let mut server = default_durable_transport(temp.path());
    admit_materialize(&mut server, &request, Some(&route), now);
    persist_lifecycle(&mut server);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route),
        vec![0xD3; len],
        now,
    );
    loop {
        let Some(post) = server.drain_outbound_chunks(1, now).pop() else {
            break;
        };
        assert!(acknowledge_reply_chunk(&mut server, &post, now));
    }
    assert!(server.outbound.is_empty());
    let key = (requester.clone(), request.request_id);
    assert!(
        server.server_request_gates[&key]
            .attempts
            .values()
            .all(|attempt| attempt.cursor == ServerResponseCursor::Complete
                && attempt.pending_flush_chunk.is_none())
    );
    drop(server);

    let mut restarted = default_durable_transport(temp.path());
    assert!(matches!(
        restarted.server_request_gates[&key]
            .attempts
            .keys()
            .next(),
        Some(ServerRequestSource::RecoveredAuthenticated(peer)) if peer == &hub
    ));
    let mut restarted_actor = NetworkReplyRouteTestFixture::new(hub);
    let rebound = restarted_actor.mint(requester.clone());
    assert!(matches!(
        restarted
            .admit_server_request(&requester, &request, Some(&rebound), &local_peer, now,)
            .expect("rebind terminal source to the new process-local capability"),
        ServerRequestAdmission::Existing
    ));
    let rebound_source = ServerRequestSource::Authenticated(rebound.source_key());
    let rebound_attempt = &restarted.server_request_gates[&key].attempts[&rebound_source];
    assert_eq!(rebound_attempt.cursor, ServerResponseCursor::Complete);
    assert!(rebound_attempt.pending_flush_chunk.is_none());
    assert!(restarted.outbound.is_empty());
    assert!(
        restarted.drain_outbound_chunks(1, now).is_empty(),
        "terminal durable progress must never rematerialize or replay response bytes"
    );
}

#[test]
fn corrupt_canonical_bytes_are_rejected() {
    let reference = reference(4, 1);
    assert!(matches!(
        decode_certified_merge_sidecar(&reference, &[1, 2, 3, 4]),
        Err(MergeSidecarError::Decode(_))
    ));
}

#[test]
fn unsupported_merge_entry_version_is_rejected_before_reference_matching() {
    let seed_reference = reference(1, 1);
    let merge_qc = seed_reference.merge_qc.clone();
    let context = MergeSigningContextV1 {
        epoch_id: seed_reference.epoch_id,
        view: merge_qc.view,
        carrier_height: merge_qc.carrier_height,
        parent_hash: merge_qc.carrier_parent_hash,
        validator_set_hash: merge_qc.validator_set_hash,
    };
    let mut entry = signing_candidate(&context, b"unsupported-version").into_entry(merge_qc);
    entry.version = MergeLedgerEntry::VERSION + 1;
    let bytes = entry.canonical_bytes();
    let reference = CertifiedMergeLedgerReference::new(&entry);

    assert!(matches!(
        decode_certified_merge_sidecar(&reference, &bytes),
        Err(MergeSidecarError::Decode(ref message))
            if message.contains("unsupported merge ledger entry version")
    ));
}

#[test]
fn signing_guard_is_restart_safe_and_rejects_equivocation() {
    let temp = tempfile::tempdir().expect("temp dir");
    let context = MergeSigningContextV1 {
        epoch_id: 4,
        view: 2,
        carrier_height: 9,
        parent_hash: HashOf::from_untyped_unchecked(Hash::new(b"parent-9")),
        validator_set_hash: HashOf::new(&vec![peer(b"validator")]),
    };
    let first = Hash::new(b"first");
    let second = Hash::new(b"second");
    let candidate = signing_candidate(&context, b"first");
    let guard = MergeSigningGuard::open(temp.path()).expect("open guard");
    guard
        .authorize(context.clone(), first, &candidate)
        .expect("first authorization");
    guard
        .authorize(context.clone(), first, &candidate)
        .expect("idempotent authorization");
    let mut unsupported_candidate = candidate.clone();
    unsupported_candidate.version = MergeLedgerCandidate::VERSION + 1;
    assert_eq!(
        guard.authorize(context.clone(), first, &unsupported_candidate),
        Err(MergeSidecarError::LocalSigningEquivocation)
    );
    assert_eq!(
        guard.authorize(context.clone(), second, &candidate),
        Err(MergeSidecarError::LocalSigningEquivocation)
    );
    drop(guard);
    let restarted = MergeSigningGuard::open(temp.path()).expect("restart guard");
    let (recovered_digest, recovered_candidate, recovered_bytes) = restarted
        .authorized_candidate(&context)
        .expect("read durable candidate")
        .expect("candidate survives restart");
    assert_eq!(recovered_digest, first);
    assert_eq!(recovered_candidate, candidate);
    assert_eq!(recovered_bytes, candidate.canonical_bytes());
    assert_eq!(
        restarted.authorize(context.clone(), second, &candidate),
        Err(MergeSidecarError::LocalSigningEquivocation)
    );

    let mut substituted = candidate.clone();
    substituted.global_state_root = Hash::new(b"substituted candidate body");
    assert_eq!(
        restarted.authorize(context, first, &substituted),
        Err(MergeSidecarError::LocalSigningEquivocation),
        "equal digest cannot substitute different canonical candidate bytes"
    );
}

#[test]
fn signing_guard_rejects_legacy_journal_without_implicit_recovery() {
    let temp = tempfile::tempdir().expect("temp dir");
    fs::create_dir(temp.path().join(LEGACY_SIGNING_GUARD_DIRS[0])).expect("create legacy journal");
    assert!(matches!(
        MergeSigningGuard::open(temp.path()),
        Err(MergeSidecarError::SigningGuard(message))
            if message.contains("authenticated candidate-body recovery")
    ));
    assert!(!temp.path().join(SIGNING_GUARD_DIR).exists());
}

#[test]
fn signing_guard_rejects_aggregate_oversize_before_recovery_scan() {
    let temp = tempfile::tempdir().expect("temp dir");
    let guard = MergeSigningGuard::open(temp.path()).expect("open guard");
    let path = guard.directory.join(format!(
        "{}.{}",
        Hash::new(b"oversized signing guard"),
        SIGNING_GUARD_RECORD_EXT
    ));
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .expect("create sparse oversized artifact");
    file.set_len(
        u64::try_from(MAX_SIGNING_GUARD_TOTAL_BYTES)
            .expect("aggregate bound fits u64")
            .saturating_add(1),
    )
    .expect("size sparse oversized artifact");
    drop(file);
    drop(guard);
    assert!(matches!(
        MergeSigningGuard::open(temp.path()),
        Err(MergeSidecarError::SigningGuard(message))
            if message.contains("aggregate bytes")
    ));
}

#[test]
fn signing_guard_rejects_oversized_candidate_temp() {
    let temp = tempfile::tempdir().expect("temp dir");
    let guard = MergeSigningGuard::open(temp.path()).expect("open guard");
    let path = guard.directory.join(format!(
        "{}.{}",
        Hash::new(b"oversized signing guard temp"),
        SIGNING_GUARD_TEMP_EXT
    ));
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .expect("create sparse oversized temp");
    file.set_len(
        u64::try_from(MAX_SIGNING_GUARD_RECORD_BYTES)
            .expect("record bound fits u64")
            .saturating_add(1),
    )
    .expect("size sparse oversized temp");
    drop(file);
    drop(guard);
    assert!(matches!(
        MergeSigningGuard::open(temp.path()),
        Err(MergeSidecarError::SigningGuard(message))
            if message.contains("unsafe signing-guard record temp")
    ));
}

#[test]
fn signing_guard_rejects_truncated_final_record() {
    let temp = tempfile::tempdir().expect("temp dir");
    let context = MergeSigningContextV1 {
        epoch_id: 5,
        view: 3,
        carrier_height: 11,
        parent_hash: HashOf::from_untyped_unchecked(Hash::new(b"parent-10")),
        validator_set_hash: HashOf::new(&vec![peer(b"validator")]),
    };
    let candidate = signing_candidate(&context, b"truncated final record");
    let guard = MergeSigningGuard::open(temp.path()).expect("open guard");
    guard
        .authorize(context.clone(), Hash::new(b"truncated"), &candidate)
        .expect("authorize candidate before truncation");
    let path = guard.record_path(&context);
    let mut bytes = fs::read(&path).expect("read exact final record");
    bytes.truncate(bytes.len() / 2);
    fs::write(path, bytes).expect("install truncated final record");
    drop(guard);
    assert!(matches!(
        MergeSigningGuard::open(temp.path()),
        Err(MergeSidecarError::SigningGuard(_))
    ));
}

#[test]
fn signing_guard_high_water_allows_more_than_record_cap_committed_epochs() {
    let temp = tempfile::tempdir().expect("temp dir");
    let roster_hash = HashOf::new(&vec![peer(b"validator")]);
    let mut guard = MergeSigningGuard::open(temp.path()).expect("open guard");
    for epoch_id in 1..=(MAX_SIGNING_GUARD_RECORDS as u64 + 64) {
        let context = MergeSigningContextV1 {
            epoch_id,
            view: 0,
            carrier_height: epoch_id + 1,
            parent_hash: HashOf::from_untyped_unchecked(Hash::new(epoch_id.to_le_bytes())),
            validator_set_hash: roster_hash,
        };
        let candidate = signing_candidate(&context, &epoch_id.to_le_bytes());
        guard
            .authorize(context, Hash::new(epoch_id.to_le_bytes()), &candidate)
            .expect("authorize next epoch");
        guard
            .advance_committed_epoch(epoch_id)
            .expect("advance committed high-water");
    }
    let restarted = MergeSigningGuard::open_with_committed_epoch(
        temp.path(),
        MAX_SIGNING_GUARD_RECORDS as u64 + 64,
    )
    .expect("restart beyond record cap");
    assert_eq!(
        restarted.committed_epoch,
        MAX_SIGNING_GUARD_RECORDS as u64 + 64
    );
}
#[test]
fn signing_guard_height_high_water_handles_many_ordinary_carrier_misses() {
    let temp = tempfile::tempdir().expect("temp dir");
    let roster_hash = HashOf::new(&vec![peer(b"validator")]);
    let mut guard = MergeSigningGuard::open(temp.path()).expect("open guard");
    let rounds = MAX_SIGNING_GUARD_RECORDS as u64 + 64;
    for carrier_height in 1..=rounds {
        let context = MergeSigningContextV1 {
            epoch_id: 1,
            view: 0,
            carrier_height,
            parent_hash: HashOf::from_untyped_unchecked(Hash::new(
                carrier_height.saturating_sub(1).to_le_bytes(),
            )),
            validator_set_hash: roster_hash,
        };
        let candidate = signing_candidate(&context, &carrier_height.to_le_bytes());
        guard
            .authorize(context, Hash::new(carrier_height.to_le_bytes()), &candidate)
            .expect("authorize exact uncommitted carrier round");
        guard
            .advance_committed_frontier(0, carrier_height)
            .expect("ordinary global block finalizes carrier height");
    }
    drop(guard);
    let restarted = MergeSigningGuard::open_with_committed_frontier(
        temp.path(),
        0,
        rounds,
        MergeSigningGuardLimits::defaults(),
    )
    .expect("restart after many ordinary blocks");
    assert_eq!(restarted.committed_carrier_height, rounds);

    let later = MergeSigningContextV1 {
        epoch_id: 1,
        view: 0,
        carrier_height: rounds + 1,
        parent_hash: HashOf::from_untyped_unchecked(Hash::new(rounds.to_le_bytes())),
        validator_set_hash: roster_hash,
    };
    let later_candidate = signing_candidate(&later, b"later candidate");
    restarted
        .authorize(later, Hash::new(b"later candidate"), &later_candidate)
        .expect("same epoch/view remains signable at a new exact carrier");
}

#[test]
fn signing_guard_reconciles_partial_temps_without_weakening_final_records() {
    let temp = tempfile::tempdir().expect("temp dir");
    let context = MergeSigningContextV1 {
        epoch_id: 2,
        view: 1,
        carrier_height: 8,
        parent_hash: HashOf::from_untyped_unchecked(Hash::new(b"parent-8")),
        validator_set_hash: HashOf::new(&vec![peer(b"validator")]),
    };
    let first = Hash::new(b"first");
    let second = Hash::new(b"second");
    let candidate = signing_candidate(&context, b"partial-temp");
    let guard = MergeSigningGuard::open(temp.path()).expect("open guard");
    guard
        .authorize(context.clone(), first, &candidate)
        .expect("authorize final record");
    let record_temp = guard.record_path(&context).with_extension("norito.tmp");
    fs::write(&record_temp, [0xA5, 0x5A]).expect("write partial record temp");
    let high_water_temp = MergeSigningGuard::high_water_temp_path(&guard.directory);
    fs::write(&high_water_temp, [0x01]).expect("write partial high-water temp");
    drop(guard);

    let restarted = MergeSigningGuard::open(temp.path()).expect("reconcile partial temps");
    assert!(!record_temp.exists());
    assert!(!high_water_temp.exists());
    assert_eq!(
        restarted.authorize(context, second, &candidate),
        Err(MergeSidecarError::LocalSigningEquivocation)
    );
}

#[cfg(unix)]
#[test]
fn signing_guard_rejects_symlink_and_unknown_temps() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("temp dir");
    let guard = MergeSigningGuard::open(temp.path()).expect("open guard");
    let target = temp.path().join("target");
    fs::write(&target, b"target").expect("write target");
    let malicious =
        guard
            .directory
            .join(format!("{}.{}", Hash::new(b"temp"), SIGNING_GUARD_TEMP_EXT));
    symlink(&target, &malicious).expect("create symlink temp");
    drop(guard);
    assert!(matches!(
        MergeSigningGuard::open(temp.path()),
        Err(MergeSidecarError::SigningGuard(_))
    ));
    fs::remove_file(&malicious).expect("remove malicious symlink");
    fs::write(
        temp.path().join(SIGNING_GUARD_DIR).join("unknown.tmp"),
        b"unknown",
    )
    .expect("write unknown temp");
    assert!(matches!(
        MergeSigningGuard::open(temp.path()),
        Err(MergeSidecarError::SigningGuard(_))
    ));
}

#[test]
fn signing_guard_prune_boundary_never_reopens_committed_context() {
    let temp = tempfile::tempdir().expect("temp dir");
    let context = MergeSigningContextV1 {
        epoch_id: 1,
        view: 0,
        carrier_height: 2,
        parent_hash: HashOf::from_untyped_unchecked(Hash::new(b"parent-1")),
        validator_set_hash: HashOf::new(&vec![peer(b"validator")]),
    };
    let candidate = signing_candidate(&context, b"prune-boundary");
    let mut guard = MergeSigningGuard::open(temp.path()).expect("open guard");
    guard
        .authorize(context.clone(), Hash::new(b"first"), &candidate)
        .expect("authorize epoch");
    guard
        .advance_committed_epoch(1)
        .expect("commit and prune epoch");
    drop(guard);
    let restarted =
        MergeSigningGuard::open_with_committed_epoch(temp.path(), 1).expect("restart guard");
    assert_eq!(
        restarted.authorize(context, Hash::new(b"conflict"), &candidate),
        Err(MergeSidecarError::LocalSigningEquivocation)
    );
}

#[test]
fn signing_guard_restart_completes_gc_after_high_water_crash_boundary() {
    let temp = tempfile::tempdir().expect("temp dir");
    let context = MergeSigningContextV1 {
        epoch_id: 1,
        view: 3,
        carrier_height: 2,
        parent_hash: HashOf::from_untyped_unchecked(Hash::new(b"parent-1")),
        validator_set_hash: HashOf::new(&vec![peer(b"validator")]),
    };
    let candidate = signing_candidate(&context, b"high-water-recovery");
    let mut guard = MergeSigningGuard::open(temp.path()).expect("open guard");
    guard
        .authorize(context.clone(), Hash::new(b"first"), &candidate)
        .expect("authorize decision");
    let record_path = guard.record_path(&context);
    let record_bytes = fs::read(&record_path).expect("capture durable decision");
    guard
        .advance_committed_frontier(1, 2)
        .expect("persist high-water and collect decision");
    assert!(!record_path.exists());

    // Recreate the exact on-disk state of a crash after the high-water was
    // fsynced but immediately before the now-idempotent record GC.
    fs::write(&record_path, record_bytes).expect("restore stale durable decision");
    drop(guard);
    let restarted = MergeSigningGuard::open_with_committed_frontier(
        temp.path(),
        1,
        2,
        MergeSigningGuardLimits::defaults(),
    )
    .expect("restart completes stale-record GC");
    assert!(!record_path.exists());
    assert_eq!(
        restarted.authorize(context, Hash::new(b"conflict"), &candidate),
        Err(MergeSidecarError::LocalSigningEquivocation)
    );
}
