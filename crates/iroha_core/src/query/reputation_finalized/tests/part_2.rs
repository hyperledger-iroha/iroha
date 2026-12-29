#[test]
fn compacted_capture_appends_all_feeds_and_replays_after_reopen() {
    let (directory, first) = compacted_all_feed_archive();
    let next = {
        let archive = open_archive(&directory, bounds());
        let previous = archive
            .latest_reconstruction_state_at_or_before(&first.key.chain_id, first.key.height)
            .expect("reconstruct compacted predecessor")
            .expect("checkpoint state exists");
        let next = build_captured_successor_state(
            Some(&previous),
            captured_all_feed_successor(&previous, 8, [0x81; 32]),
            std::slice::from_ref(&previous.authority_policy),
        )
        .expect("append every retained feed");
        assert_eq!(next.proof_outcomes.prefix, previous.proof_outcomes.prefix);
        assert_eq!(next.journal_events.prefix, previous.journal_events.prefix);
        assert_eq!(next.repair_events.prefix, previous.repair_events.prefix);
        assert_eq!(
            next.orderbook_events.prefix,
            previous.orderbook_events.prefix
        );
        assert_eq!(next.reserve_events.prefix, previous.reserve_events.prefix);
        assert_eq!(next.proof_outcomes.retained_suffix.len(), 1);
        assert_eq!(next.journal_events.retained_suffix.len(), 1);
        assert_eq!(next.repair_events.retained_suffix.len(), 1);
        assert_eq!(next.orderbook_events.retained_suffix.len(), 1);
        assert_eq!(next.reserve_events.retained_suffix.len(), 1);
        let authority_policy_history = vec![next.authority_policy.clone()];
        archive
            .insert_captured_state(next.clone(), authority_policy_history)
            .expect("insert retained capture");
        let index = archive.read_index().expect("read capture index");
        let checkpoint = index
            .checkpoints
            .get(&first.key.chain_id)
            .expect("active checkpoint");
        let anchor = index
            .by_height
            .get(&(next.key.chain_id.clone(), next.key.height))
            .expect("captured successor anchor");
        assert_eq!(anchor.manifest.predecessor, Some(first.key.clone()));
        assert_eq!(
            anchor.manifest.predecessor_anchor_digest,
            Some(
                checkpoint
                    .persisted
                    .checkpoint
                    .retention_floor_anchor_digest
            )
        );
        next
    };

    let reopened = open_archive(&directory, bounds());
    let restored = reopened
        .latest_reconstruction_state_at_or_before(&next.key.chain_id, next.key.height)
        .expect("reconstruct retained successor after reopen")
        .expect("retained successor exists");
    assert_eq!(restored, next);
    let previous = reopened
        .latest_reconstruction_state_at_or_before(&first.key.chain_id, first.key.height)
        .expect("reconstruct replay predecessor")
        .expect("checkpoint predecessor exists");
    let replay = build_captured_successor_state(
        Some(&previous),
        captured_all_feed_successor(&previous, 8, [0x81; 32]),
        std::slice::from_ref(&previous.authority_policy),
    )
    .expect("rebuild exact retained capture");
    let authority_policy_history = vec![replay.authority_policy.clone()];
    assert_eq!(
        reopened
            .insert_captured_state(replay, authority_policy_history)
            .expect("replay retained capture"),
        ReputationFinalizedArchiveInsertOutcome::ExactReplay
    );
    assert!(matches!(
        reopened.get_exact(&next.key),
        Err(ReputationFinalizedArchiveError::HistoryPruned { .. })
    ));
}

#[test]
fn compacted_capture_rejects_prefix_cursor_substitution_and_feed_gaps() {
    let (directory, first) = compacted_all_feed_archive();
    let archive = open_archive(&directory, bounds());
    let previous = archive
        .latest_reconstruction_state_at_or_before(&first.key.chain_id, first.key.height)
        .expect("reconstruct compacted predecessor")
        .expect("checkpoint state exists");

    let mut gapped = captured_all_feed_successor(&previous, 8, [0x81; 32]);
    gapped.journal_events[0].sequence = 3;
    assert_invalid_captured_successor(&previous, gapped);

    let mut forked = captured_all_feed_successor(&previous, 8, [0x81; 32]);
    forked.proof_outcomes[0].block_height = first.key.height;
    forked.proof_outcomes[0].block_hash = [0x72; 32];
    forked.proof_outcomes[0].event_index = 1;
    assert_invalid_captured_successor(&previous, forked);

    let mut substituted = previous.clone();
    substituted
        .reserve_events
        .prefix
        .pruned_through
        .as_mut()
        .expect("reserve prefix cursor")
        .sequence = 2;
    let empty = CapturedReputationSuccessorV1 {
        key: ReputationFinalizedArchiveKeyV1::try_new(first.key.chain_id.clone(), 8, [0x81; 32])
            .expect("construct malformed-cursor successor"),
        finalized_at_unix_ms: substituted.finalized_at_unix_ms + 1,
        authority_policy: substituted.authority_policy.clone(),
        proof_outcomes: Vec::new(),
        journal_events: Vec::new(),
        repair_events: Vec::new(),
        orderbook_events: Vec::new(),
        reserve_events: Vec::new(),
        reserve_providers: substituted.reserve_providers.clone(),
    };
    assert_invalid_captured_successor(&substituted, empty);

    let mut future_prefix = previous;
    let future_cursor = future_prefix
        .journal_events
        .prefix
        .pruned_through
        .as_mut()
        .expect("journal prefix cursor");
    future_cursor.block_height = first.key.height + 1;
    future_cursor.block_hash = [0x81; 32];
    assert!(matches!(
        future_prefix.validate(),
        Err(ReputationFinalizedArchiveError::InvalidCheckpoint {
            reason: "feed prefix terminal cursor crosses or disagrees with its retention-floor anchor",
        })
    ));
}

#[test]
fn recommitted_checkpoint_rejects_future_and_cross_feed_prefix_terminals() {
    let future_directory = tempdir().expect("create future-prefix archive directory");
    let first = projection_with_all_feeds(7, [0x71; 32]);
    let mut persisted = {
        let archive = open_archive(&future_directory, bounds());
        archive
            .insert(first.clone())
            .expect("insert future-prefix retention floor");
        publish_test_checkpoint(&archive, &first.key)
    };
    let future_event = journal_event(
        &first.authority_policy.policy,
        2,
        first.key.height + 1,
        [0x81; 32],
        0x42,
    );
    let future_prefix_digest = first
        .journal_events
        .iter()
        .chain(std::iter::once(&future_event))
        .try_fold([0; 32], |digest, event| {
            rolling_domain_digest(JOURNAL_PREFIX_DIGEST_DOMAIN_V1, digest, event)
        })
        .expect("commit canonical journal prefix through H+1");
    persisted.checkpoint.journal_prefix = ReputationFeedPrefixSummaryV1 {
        pruned_through: Some(event_position(journal_event_identity(&future_event))),
        rolling_prefix_digest: future_prefix_digest,
        pruned_event_count: 2,
    };
    let checkpoints = archive_root(&future_directory).join(CHECKPOINTS_DIRECTORY);
    let replacement_path =
        replace_test_checkpoint_with_recomputed_content_address(&checkpoints, persisted);
    assert!(replacement_path.is_file());
    assert_invalid_checkpoint(
        &future_directory,
        "feed prefix terminal cursor crosses or disagrees with its retention-floor anchor",
    );

    let cross_feed_directory = tempdir().expect("create cross-feed-prefix archive directory");
    let first = projection_with_all_feeds(7, [0x71; 32]);
    let mut second = first.clone();
    second.key = ReputationFinalizedArchiveKeyV1::try_new(
        second.key.chain_id.clone(),
        first.key.height + 1,
        [0x81; 32],
    )
    .expect("construct cross-feed retention floor");
    second.finalized_at_unix_ms += 1;
    let mut persisted = {
        let archive = open_archive(&cross_feed_directory, bounds());
        archive
            .insert(first)
            .expect("insert cross-feed predecessor");
        archive
            .insert(second.clone())
            .expect("insert cross-feed retention floor");
        publish_test_checkpoint(&archive, &second.key)
    };
    persisted
        .checkpoint
        .proof_prefix
        .pruned_through
        .as_mut()
        .expect("proof prefix cursor")
        .block_hash = [0x72; 32];
    let checkpoints = archive_root(&cross_feed_directory).join(CHECKPOINTS_DIRECTORY);
    let replacement_path =
        replace_test_checkpoint_with_recomputed_content_address(&checkpoints, persisted);
    assert!(replacement_path.is_file());
    assert_invalid_checkpoint(
        &cross_feed_directory,
        "retained feeds disagree on a finalized block hash",
    );
}

#[test]
fn checkpoint_tamper_and_policy_gc_fail_closed() {
    let tampered_directory = tempdir().expect("create tamper archive directory");
    let projection = sample_projection(7, [0x71; 32]);
    let checkpoint_path = {
        let archive = open_archive(&tampered_directory, bounds());
        archive
            .insert(projection.clone())
            .expect("insert tamper projection");
        let persisted = publish_test_checkpoint(&archive, &projection.key);
        archive
            .checkpoints
            .join(checkpoint_file_name(persisted.checkpoint_digest))
    };
    let bytes = fs::read(&checkpoint_path).expect("read test checkpoint");
    let mut persisted: PersistedReputationFinalizedVirtualBaseCheckpointV1 =
        decode_from_bytes_with_limits(&bytes, bounds().decode_limits())
            .expect("decode test checkpoint");
    persisted.checkpoint.cumulative_pruned_anchor_bytes += 1;
    fs::write(
        &checkpoint_path,
        norito::to_bytes(&persisted).expect("encode tampered checkpoint"),
    )
    .expect("write tampered checkpoint");
    assert!(matches!(
        ReputationFinalizedArchive::try_open(archive_root(&tampered_directory), bounds()),
        Err(ReputationFinalizedArchiveError::CheckpointDigestMismatch)
    ));

    let gc_directory = tempdir().expect("create policy-GC archive directory");
    let first = sample_projection(7, [0x71; 32]);
    let mut second = first.clone();
    second.key =
        ReputationFinalizedArchiveKeyV1::try_new(second.key.chain_id.clone(), 8, [0x81; 32])
            .expect("construct policy successor key");
    second.finalized_at_unix_ms += 1;
    let mut rotated = second.authority_policy.policy.clone();
    rotated.revision += 1;
    rotated.predecessor_policy_digest = Some(first.authority_policy.policy_digest);
    second.authority_policy = ReputationJournalAuthorityPolicyRecordV1::try_new(
        rotated,
        account(4),
        first.finalized_at_unix_ms,
    )
    .expect("construct exact successor policy");
    {
        let archive = open_archive(&gc_directory, bounds());
        archive.insert(first).expect("insert old policy anchor");
        archive
            .insert(second.clone())
            .expect("insert rotated policy anchor");
        assert_directory_entry_count(&archive.policies, "read policies before GC", 2);
        publish_test_checkpoint(&archive, &second.key);
    }
    let reopened = open_archive(&gc_directory, bounds());
    assert_directory_entry_count(&reopened.policies, "read policies after GC", 1);
    assert_eq!(
        reopened.health_generation().expect("stable GC generation"),
        3
    );
}

#[test]
fn exact_hit_miss_and_replay_are_identity_pinned() {
    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let projection = sample_projection(7, [0x71; 32]);
    assert_eq!(
        archive
            .insert(projection.clone())
            .expect("insert projection"),
        ReputationFinalizedArchiveInsertOutcome::Inserted
    );
    assert_eq!(
        archive
            .insert(projection.clone())
            .expect("accept exact replay"),
        ReputationFinalizedArchiveInsertOutcome::ExactReplay
    );
    assert_eq!(
        archive
            .get_exact(&projection.key)
            .expect("read exact projection"),
        Some(projection.clone())
    );

    let missing = ReputationFinalizedArchiveKeyV1::try_new(
        projection.key.chain_id.clone(),
        projection.key.height,
        [0x72; 32],
    )
    .expect("valid missing key");
    assert_eq!(archive.get_exact(&missing).expect("read exact miss"), None);
}

#[test]
fn archive_reopens_and_selects_latest_bounded_anchor() {
    let directory = tempdir().expect("create archive directory");
    let first = sample_projection(7, [0x71; 32]);
    let second = sample_projection(9, [0x91; 32]);
    {
        let archive = open_archive(&directory, bounds());
        archive.insert(first.clone()).expect("insert first");
        archive.insert(second.clone()).expect("insert second");
    }

    let reopened = open_archive(&directory, bounds());
    assert_eq!(reopened.health_generation().expect("indexed generation"), 2);
    assert_eq!(
        reopened
            .latest_at_or_before(&first.key.chain_id, 8)
            .expect("select bounded anchor"),
        Some(first)
    );
    assert_eq!(
        reopened
            .latest_at_or_before(&second.key.chain_id, 9)
            .expect("select latest anchor"),
        Some(second)
    );
}

#[test]
fn policy_predecessor_closure_survives_compaction_restart() {
    let directory = tempdir().expect("create archive directory");
    let first = sample_projection(7, [0x71; 32]);
    let second = rotated_projection(&first, 8, [0x81; 32], 0x51);
    let third = rotated_projection(&second, 9, [0x91; 32], 0x52);
    {
        let archive = open_archive(&directory, bounds());
        archive.insert(first.clone()).expect("insert first policy");
        archive
            .insert(second.clone())
            .expect("insert second policy");
        archive.insert(third.clone()).expect("insert third policy");
        let (_, history) = archive
            .latest_at_or_before_with_policy_history(&third.key.chain_id, third.key.height)
            .expect("read latest policy history")
            .expect("latest projection exists");
        assert_eq!(
            history,
            vec![
                first.authority_policy.clone(),
                second.authority_policy.clone(),
                third.authority_policy.clone(),
            ]
        );
        publish_test_checkpoint(&archive, &third.key);
    }

    let archive = open_archive(&directory, bounds());
    {
        let index = archive.read_index().expect("read restarted index");
        assert_eq!(
            index.policies.len(),
            3,
            "checkpoint GC must retain the complete active predecessor closure"
        );
    }
    let mut successor = sample_projection(10, [0xA1; 32]);
    successor.authority_policy = third.authority_policy.clone();
    archive
        .insert(successor.clone())
        .expect("insert post-compaction successor");
    let (selected, history) = archive
        .latest_at_or_before_with_policy_history(&successor.key.chain_id, successor.key.height)
        .expect("read restarted policy history")
        .expect("successor exists");
    assert_eq!(selected, successor);
    assert_eq!(
        history,
        vec![
            first.authority_policy,
            second.authority_policy,
            third.authority_policy,
        ]
    );
}

#[test]
fn captured_policy_history_accepts_same_block_revision_jump_and_recovers() {
    let directory = tempdir().expect("create archive directory");
    let first_projection = sample_projection(7, [0x71; 32]);
    let first = ReputationReconstructionStateV1::from_projection(first_projection);
    let rotation_time = first.finalized_at_unix_ms;
    let second = rotated_policy_record(&first.authority_policy, 0x51, rotation_time);
    let third = rotated_policy_record(&second, 0x52, rotation_time);
    let authority_policy_history = vec![
        first.authority_policy.clone(),
        second.clone(),
        third.clone(),
    ];
    let next = build_captured_successor_state(
        Some(&first),
        CapturedReputationSuccessorV1 {
            key: ReputationFinalizedArchiveKeyV1::try_new(
                first.key.chain_id.clone(),
                8,
                [0x81; 32],
            )
            .expect("construct captured successor key"),
            finalized_at_unix_ms: first.finalized_at_unix_ms + 1,
            authority_policy: third,
            proof_outcomes: Vec::new(),
            journal_events: Vec::new(),
            repair_events: Vec::new(),
            orderbook_events: Vec::new(),
            reserve_events: Vec::new(),
            reserve_providers: first.reserve_providers.clone(),
        },
        &authority_policy_history,
    )
    .expect("capture two same-block rotations");
    {
        let archive = open_archive(&directory, bounds());
        archive
            .insert_captured_state(first.clone(), vec![first.authority_policy.clone()])
            .expect("insert revision-one capture");
        archive
            .insert_captured_state(next.clone(), authority_policy_history.clone())
            .expect("insert revision-three capture");
    }

    let reopened = open_archive(&directory, bounds());
    assert_eq!(
        reopened
            .latest_reconstruction_state_at_or_before(&next.key.chain_id, next.key.height)
            .expect("reconstruct revision-jump capture")
            .expect("revision-jump capture exists"),
        next
    );
    let index = reopened.read_index().expect("read recovered policy index");
    assert_eq!(
        resolve_authority_policy_history(
            &index,
            &authority_policy_history[2],
            first.finalized_at_unix_ms + 1,
        )
        .expect("recover complete authority-policy history"),
        authority_policy_history
    );
}

#[test]
fn captured_policy_history_rejects_divergent_previous_revision() {
    let directory = tempdir().expect("create archive directory");
    let revision_one =
        ReputationReconstructionStateV1::from_projection(sample_projection(7, [0x71; 32]));
    let activation_time = revision_one.finalized_at_unix_ms;
    let canonical_second =
        rotated_policy_record(&revision_one.authority_policy, 0x61, activation_time);
    let mut previous = revision_one.clone();
    previous.authority_policy = canonical_second.clone();
    let canonical_history = vec![revision_one.authority_policy.clone(), canonical_second];
    let archive = open_archive(&directory, bounds());
    archive
        .insert_captured_state(previous.clone(), canonical_history)
        .expect("insert canonical revision-two capture");

    let divergent_second =
        rotated_policy_record(&revision_one.authority_policy, 0x71, activation_time);
    let divergent_third = rotated_policy_record(&divergent_second, 0x72, activation_time);
    let divergent_history = vec![
        revision_one.authority_policy,
        divergent_second,
        divergent_third.clone(),
    ];
    let error = build_captured_successor_state(
        Some(&previous),
        CapturedReputationSuccessorV1 {
            key: ReputationFinalizedArchiveKeyV1::try_new(
                previous.key.chain_id.clone(),
                8,
                [0x81; 32],
            )
            .expect("construct divergent successor key"),
            finalized_at_unix_ms: previous.finalized_at_unix_ms + 1,
            authority_policy: divergent_third,
            proof_outcomes: Vec::new(),
            journal_events: Vec::new(),
            repair_events: Vec::new(),
            orderbook_events: Vec::new(),
            reserve_events: Vec::new(),
            reserve_providers: previous.reserve_providers.clone(),
        },
        &divergent_history,
    )
    .expect_err("divergent revision-two lineage must fail closed");
    assert!(matches!(
        error,
        ReputationFinalizedArchiveError::InvalidProjection {
            reason: "authority policy history substitutes the previous active record",
        }
    ));
}

#[test]
fn restart_rejects_missing_policy_predecessor_artifact() {
    let directory = tempdir().expect("create archive directory");
    let first = sample_projection(7, [0x71; 32]);
    let second = rotated_projection(&first, 8, [0x81; 32], 0x61);
    {
        let archive = open_archive(&directory, bounds());
        archive.insert(first.clone()).expect("insert first policy");
        archive.insert(second).expect("insert second policy");
        let first_persisted = PersistedReputationAuthorityPolicyV1::try_new(first.authority_policy)
            .expect("persisted first policy");
        fs::remove_file(
            archive
                .policies
                .join(policy_file_name(first_persisted.record_digest)),
        )
        .expect("remove predecessor artifact");
    }

    assert!(matches!(
        ReputationFinalizedArchive::try_open(archive_root(&directory), bounds()),
        Err(ReputationFinalizedArchiveError::MissingPolicy { .. })
    ));
}

#[test]
fn checkpoint_history_commitment_rejects_substituted_predecessor_metadata() {
    let directory = tempdir().expect("create archive directory");
    let first = sample_projection(7, [0x71; 32]);
    let second = rotated_projection(&first, 8, [0x81; 32], 0x62);
    {
        let archive = open_archive(&directory, bounds());
        archive.insert(first.clone()).expect("insert first policy");
        archive
            .insert(second.clone())
            .expect("insert second policy");
        publish_test_checkpoint(&archive, &second.key);
    }
    {
        let archive = open_archive(&directory, bounds());
        let original =
            PersistedReputationAuthorityPolicyV1::try_new(first.authority_policy.clone())
                .expect("persist original predecessor");
        fs::remove_file(
            archive
                .policies
                .join(policy_file_name(original.record_digest)),
        )
        .expect("remove original predecessor");
        let substituted_policy = first.authority_policy.policy.clone();
        let substituted_activation = first.authority_policy.activated_at_unix_ms;
        let substituted = ReputationJournalAuthorityPolicyRecordV1::try_new(
            substituted_policy,
            account(0x7F),
            substituted_activation,
        )
        .expect("construct substituted activation metadata");
        let substituted = PersistedReputationAuthorityPolicyV1::try_new(substituted)
            .expect("persist substituted predecessor");
        let bytes = encode_bounded_artifact(&substituted, archive.bounds)
            .expect("encode substituted predecessor");
        let path = archive
            .policies
            .join(policy_file_name(substituted.record_digest));
        publish_immutable_bytes(&archive.policies, archive.policies_identity, &path, &bytes)
            .expect("publish substituted predecessor");
    }

    assert_invalid_checkpoint(
        &directory,
        "checkpoint authority-policy history commitment was substituted",
    );
}

#[test]
fn activation_floor_is_explicit_and_survives_restart() {
    let directory = tempdir().expect("create archive directory");
    let first = sample_projection(7, [0x71; 32]);
    let second = sample_projection(9, [0x91; 32]);
    {
        let archive = open_archive(&directory, bounds());
        assert_eq!(
            archive
                .activation_floor(&first.key.chain_id)
                .expect("read empty activation floor"),
            None
        );
        archive.insert(first.clone()).expect("insert first");
        archive.insert(second).expect("insert second");
        assert_eq!(
            archive
                .activation_floor(&first.key.chain_id)
                .expect("read activation floor"),
            Some(first.key.clone())
        );
    }

    let reopened = open_archive(&directory, bounds());
    assert_eq!(
        reopened
            .activation_floor(&first.key.chain_id)
            .expect("read restarted activation floor"),
        Some(first.key)
    );
}

#[test]
fn archive_before_view_publication_restarts_as_exact_replay() {
    let directory = tempdir().expect("create archive directory");
    let projection = sample_projection(7, [0x71; 32]);
    {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(projection.clone())
            .expect("simulate archive publication before WSV publication");
    }

    let reopened = open_archive(&directory, bounds());
    reopened
        .require_contiguous_capture_key(&projection.key)
        .expect("same Kura-authenticated key remains admissible on replay");
    assert_eq!(
        reopened
            .insert(projection.clone())
            .expect("reconcile exact archived projection"),
        ReputationFinalizedArchiveInsertOutcome::ExactReplay
    );
    assert_eq!(
        reopened
            .get_exact(&projection.key)
            .expect("read reconciled projection"),
        Some(projection)
    );
}

#[test]
fn qualification_coverage_rejects_every_gap_above_activation_floor() {
    let chain_id = ChainId::from("reputation-test-chain");
    let key = |height, marker| {
        ReputationFinalizedArchiveKeyV1::try_new(chain_id.clone(), height, [marker; 32])
            .expect("construct coverage key")
    };
    let contiguous = vec![
        (key(7, 0x71), 1_700_000_000_007),
        (key(8, 0x81), 1_700_000_000_008),
        (key(9, 0x91), 1_700_000_000_009),
    ];
    validate_contiguous_archive_coverage(&chain_id, &contiguous)
        .expect("contiguous activation coverage");

    let gapped = vec![contiguous[0].clone(), contiguous[2].clone()];
    assert!(matches!(
        validate_contiguous_archive_coverage(&chain_id, &gapped),
        Err(ReputationFinalizedArchiveError::ArchiveCoverageGap {
            missing_height: 8,
            observed_height: 9,
            ..
        })
    ));

    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    archive
        .insert(sample_projection(7, [0x71; 32]))
        .expect("insert activation floor");
    assert!(matches!(
        archive.require_contiguous_capture_key(&key(9, 0x91)),
        Err(ReputationFinalizedArchiveError::ArchiveCoverageGap {
            missing_height: 8,
            observed_height: 9,
            ..
        })
    ));
}

#[test]
fn capture_pagination_is_strict_and_memory_bounded() {
    let mut pages = VecDeque::from([
        (
            None,
            CapturePage {
                rows: vec![1_u64, 2],
                has_more: true,
                next_after: Some(2),
            },
        ),
        (
            Some(2),
            CapturePage {
                rows: vec![3_u64],
                has_more: false,
                next_after: None,
            },
        ),
    ]);
    let mut budget = ProjectionCaptureBudget::new(1 << 20);
    let rows = collect_capture_pages(
        "test rows",
        None,
        &mut budget,
        |after| {
            let (expected_after, page) = pages.pop_front().expect("expected capture page");
            assert_eq!(after, expected_after);
            Ok(page)
        },
        |row| *row,
    )
    .expect("collect strict capture pages");
    assert_eq!(rows, vec![1, 2, 3]);
    assert!(pages.is_empty());

    let mut invalid_budget = ProjectionCaptureBudget::new(0);
    assert!(matches!(
        collect_capture_pages(
            "bounded rows",
            None,
            &mut invalid_budget,
            |_| Ok(CapturePage {
                rows: vec![1_u64],
                has_more: false,
                next_after: None,
            }),
            |row| *row,
        ),
        Err(
            ReputationFinalizedArchiveError::ProjectionCaptureBudgetExceeded {
                projection: "bounded rows",
                ..
            }
        )
    ));

    let mut continuation_budget = ProjectionCaptureBudget::new(1 << 20);
    assert!(matches!(
        collect_capture_pages(
            "bad continuation",
            None,
            &mut continuation_budget,
            |_| Ok(CapturePage {
                rows: vec![1_u64],
                has_more: true,
                next_after: Some(2),
            }),
            |row| *row,
        ),
        Err(
            ReputationFinalizedArchiveError::ProjectionCapturePagination {
                projection: "bad continuation",
                reason: "capture continuation differs from the terminal row",
            }
        )
    ));
}

#[cfg(any(unix, windows))]
#[test]
fn writer_ownership_rejects_a_live_contender_and_releases_on_drop() {
    let directory = tempdir().expect("create archive directory");
    let root = archive_root(&directory);
    let first = ReputationFinalizedArchive::try_open(&root, bounds()).expect("open first archive");

    assert!(matches!(
        ReputationFinalizedArchive::try_open(&root, bounds()),
        Err(ReputationFinalizedArchiveError::WriterBusy { .. })
    ));

    drop(first);
    ReputationFinalizedArchive::try_open(root, bounds())
        .expect("kernel released writer ownership after drop");
}

#[test]
fn tampered_record_fails_bounded_canonical_read_and_restart() {
    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let projection = sample_projection(7, [0x71; 32]);
    archive
        .insert(projection.clone())
        .expect("insert projection");
    let path = archive
        .record_path(&projection.key)
        .expect("derive record path");
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .expect("open record for corruption");
    let last = file
        .metadata()
        .expect("read record metadata")
        .len()
        .checked_sub(1)
        .expect("record is not empty");
    file.seek(SeekFrom::Start(last))
        .expect("seek to final record byte");
    let mut original = [0_u8; 1];
    file.read_exact(&mut original)
        .expect("read final record byte");
    file.seek(SeekFrom::Start(last))
        .expect("rewind to final record byte");
    file.write_all(&[original[0] ^ 0xFF])
        .expect("corrupt final record byte");
    file.sync_all().expect("sync record corruption");

    assert!(archive.get_exact(&projection.key).is_err());
    drop(archive);
    assert!(ReputationFinalizedArchive::try_open(archive_root(&directory), bounds()).is_err());
}

#[test]
fn exact_path_rejects_a_valid_record_for_another_anchor() {
    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let first = sample_projection(7, [0x71; 32]);
    let second = sample_projection(8, [0x81; 32]);
    archive.insert(first.clone()).expect("insert first");
    archive.insert(second.clone()).expect("insert second");
    let first_path = archive.record_path(&first.key).expect("first path");
    let second_path = archive.record_path(&second.key).expect("second path");
    fs::copy(second_path, first_path).expect("substitute canonical second record");

    assert!(matches!(
        archive.get_exact(&first.key),
        Err(ReputationFinalizedArchiveError::ExactKeyMismatch { .. })
    ));
}

#[test]
fn record_and_aggregate_bounds_fail_closed() {
    let directory = tempdir().expect("create archive directory");
    let tiny = ReputationFinalizedArchiveBounds::try_new(32, 1, 32).expect("valid tiny bounds");
    let archive = open_archive(&directory, tiny);
    assert!(matches!(
        archive.insert(sample_projection(7, [0x71; 32])),
        Err(ReputationFinalizedArchiveError::RecordTooLarge { .. })
    ));

    let directory = tempdir().expect("create second archive directory");
    let one_record = ReputationFinalizedArchiveBounds::try_new(1 << 20, 1, 2 << 20)
        .expect("valid one-record bounds");
    let archive = open_archive(&directory, one_record);
    archive
        .insert(sample_projection(7, [0x71; 32]))
        .expect("insert first projection");
    assert!(matches!(
        archive.insert(sample_projection(8, [0x81; 32])),
        Err(ReputationFinalizedArchiveError::RetentionRequired { .. })
    ));
}

#[test]
fn policy_first_crash_retains_a_bounded_nonqualifying_cache_entry() {
    let directory = tempdir().expect("create archive directory");
    let one_per_namespace = ReputationFinalizedArchiveBounds::try_new(1 << 20, 1, 4 << 20)
        .expect("valid one-per-namespace bounds");
    let projection = sample_projection(7, [0x71; 32]);
    let (orphan_digest, orphan_path, orphan_bytes) = {
        let archive = open_archive(&directory, one_per_namespace);
        let policy =
            PersistedReputationAuthorityPolicyV1::try_new(projection.authority_policy.clone())
                .expect("construct persisted policy");
        let bytes =
            encode_bounded_artifact(&policy, one_per_namespace).expect("encode orphan policy");
        let path = archive
            .policies
            .join(policy_file_name(policy.record_digest));

        // Simulate process loss after the policy-first durable publication
        // and before the corresponding anchor publication.
        publish_immutable_bytes(&archive.policies, archive.policies_identity, &path, &bytes)
            .expect("publish policy crash artifact");
        (policy.record_digest, path, bounded_bytes_len(&bytes))
    };

    let archive = open_archive(&directory, one_per_namespace);
    assert!(
        orphan_path.is_file(),
        "restart retains immutable policy bytes"
    );
    {
        let index = archive.read_index().expect("read restarted index");
        assert_eq!(index.anchor_count, 0);
        assert_eq!(index.policy_count, 1);
        assert_eq!(index.total_bytes, orphan_bytes);
        assert!(index.policies.contains_key(&orphan_digest));
    }
    assert!(matches!(
        archive.health_generation(),
        Err(ReputationFinalizedArchiveError::ArchiveUnavailable { .. })
    ));

    let mut different_policy = projection.clone();
    let mut different_body = different_policy.authority_policy.policy.clone();
    different_body.por_recorder_authority = account(0x61);
    different_policy.authority_policy = ReputationJournalAuthorityPolicyRecordV1::try_new(
        different_body,
        account(0x62),
        1_700_000_000_000,
    )
    .expect("construct different genesis policy");
    assert!(matches!(
        archive.insert(different_policy),
        Err(ReputationFinalizedArchiveError::RetentionRequired {
            proposed_policy_entries: 2,
            maximum_policy_entries: 1,
            ..
        })
    ));

    archive
        .insert(projection.clone())
        .expect("matching anchor reuses retained policy");
    {
        let index = archive.read_index().expect("read recovered index");
        assert_eq!(index.anchor_count, 1);
        assert_eq!(index.policy_count, 1);
        assert_eq!(index.policies.len(), 1);
        assert!(index.total_bytes > orphan_bytes);
    }
    assert_eq!(
        archive
            .health_generation()
            .expect("referenced anchor qualifies archive"),
        1
    );

    let mut successor = projection;
    successor.key =
        ReputationFinalizedArchiveKeyV1::try_new(successor.key.chain_id.clone(), 8, [0x81; 32])
            .expect("construct successor key");
    successor.finalized_at_unix_ms += 1;
    assert!(matches!(
        archive.insert(successor),
        Err(ReputationFinalizedArchiveError::RetentionRequired {
            proposed_entries: 2,
            maximum_entries: 1,
            ..
        })
    ));
}

#[test]
fn conflicting_content_and_finalized_fork_are_rejected() {
    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let original = sample_projection(7, [0x71; 32]);
    archive.insert(original.clone()).expect("insert original");

    let mut conflict = original.clone();
    conflict.finalized_at_unix_ms += 1;
    assert!(matches!(
        archive.insert(conflict),
        Err(ReputationFinalizedArchiveError::ConflictingProjection { .. })
    ));
    assert!(matches!(
        archive.insert(sample_projection(7, [0x72; 32])),
        Err(ReputationFinalizedArchiveError::FinalizedFork { .. })
    ));
}

#[test]
fn append_only_deltas_grow_linearly_and_reconstruct_full_history() {
    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let mut latest = sample_projection(7, [0x70; 32]);
    let mut full_projection_bytes = 0_u64;
    for offset in 0_u8..8 {
        let height = 7 + u64::from(offset);
        let block_hash = [0x70 + offset; 32];
        latest.key = ReputationFinalizedArchiveKeyV1::try_new(
            latest.key.chain_id.clone(),
            height,
            block_hash,
        )
        .expect("valid advancing key");
        latest.finalized_at_unix_ms = 1_750_000_000_000 + height;
        latest.journal_events.push(journal_event(
            &latest.authority_policy.policy,
            u64::from(offset) + 1,
            height,
            block_hash,
            0x20 + offset,
        ));
        full_projection_bytes = full_projection_bytes
            .checked_add(bounded_bytes_len(
                &norito::to_bytes(&latest).expect("encode full projection"),
            ))
            .expect("full projection byte count");
        archive
            .insert(latest.clone())
            .expect("append compact anchor delta");
        let persisted = archive
            .load_anchor_at(
                &archive
                    .record_path(&latest.key)
                    .expect("derive compact anchor path"),
                Some(&latest.key),
            )
            .expect("load compact anchor");
        assert_eq!(persisted.delta.journal_events.len(), 1);
    }

    let compact_anchor_bytes = fs::read_dir(&archive.anchors)
        .expect("read anchor directory")
        .try_fold(0_u64, |total, entry| {
            let size = entry?.metadata()?.len();
            Ok::<_, io::Error>(total + size)
        })
        .expect("sum compact anchor bytes");
    assert!(compact_anchor_bytes < full_projection_bytes);
    assert_directory_entry_count(&archive.policies, "read policy directory", 1);
    assert_eq!(
        archive
            .get_exact(&latest.key)
            .expect("reconstruct compact tip"),
        Some(latest)
    );
    assert_eq!(archive.health_generation().expect("live generation"), 8);
}

#[test]
fn reserve_provider_deltas_reconstruct_upserts_and_removals() {
    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let mut first = sample_projection(7, [0x71; 32]);
    first.reserve_providers = vec![reserve_account(0x21, 1), reserve_account(0x31, 1)];
    archive.insert(first.clone()).expect("insert provider base");

    let mut second = first.clone();
    second.key =
        ReputationFinalizedArchiveKeyV1::try_new(second.key.chain_id.clone(), 8, [0x81; 32])
            .expect("valid second key");
    second.finalized_at_unix_ms += 1;
    second.reserve_providers = vec![reserve_account(0x31, 2), reserve_account(0x41, 1)];
    archive
        .insert(second.clone())
        .expect("insert provider delta");

    let persisted = archive
        .load_anchor_at(
            &archive
                .record_path(&second.key)
                .expect("derive provider-delta path"),
            Some(&second.key),
        )
        .expect("load provider delta");
    assert_eq!(
        persisted.delta.reserve_provider_removals,
        vec![ProviderId::new([0x21; 32])]
    );
    assert_eq!(
        persisted
            .delta
            .reserve_provider_upserts
            .iter()
            .map(|account| account.terms.provider_id)
            .collect::<Vec<_>>(),
        vec![ProviderId::new([0x31; 32]), ProviderId::new([0x41; 32])]
    );
    assert_eq!(
        archive.get_exact(&first.key).expect("reconstruct base"),
        Some(first)
    );
    assert_eq!(
        archive.get_exact(&second.key).expect("reconstruct delta"),
        Some(second)
    );
}

#[test]
fn cross_feed_hash_disagreement_and_noncanonical_reserve_accounts_fail() {
    let mut cross_feed = sample_projection(8, [0x81; 32]);
    cross_feed.journal_events.push(journal_event(
        &cross_feed.authority_policy.policy,
        1,
        7,
        [0x71; 32],
        0x21,
    ));
    cross_feed
        .orderbook_events
        .push(orderbook_event(7, [0x72; 32]));
    assert!(matches!(
        cross_feed.validate(),
        Err(ReputationFinalizedArchiveError::InvalidProjection { .. })
    ));

    let (mut invalid_debt, mut account) = invalid_reserve_projection_fixture();
    account.debt_principal = XorQuantity::try_from_micro(2_000_000_000).expect("debt fixture");
    assert_invalid_reserve_projection(&mut invalid_debt, account);

    let (mut invalid_interest, mut account) = invalid_reserve_projection_fixture();
    account.accrued_interest = XorQuantity::try_from_micro(1).expect("interest fixture");
    assert_invalid_reserve_projection(&mut invalid_interest, account);

    let (mut invalid_pending, mut account) = invalid_reserve_projection_fixture();
    account.pending_movements = RESERVE_MAX_PENDING_MOVEMENTS_V1 + 1;
    assert_invalid_reserve_projection(&mut invalid_pending, account);

    let (mut invalid_appeals, mut account) = invalid_reserve_projection_fixture();
    account.open_appeals = RESERVE_MAX_OPEN_APPEALS_V1 + 1;
    assert_invalid_reserve_projection(&mut invalid_appeals, account);

    let (mut invalid_timestamp, mut account) = invalid_reserve_projection_fixture();
    account.updated_at_unix = 1_800_000_000;
    assert_invalid_reserve_projection(&mut invalid_timestamp, account);
}

#[test]
fn synchronized_index_keeps_concurrent_reads_on_complete_generations() {
    let directory = tempdir().expect("create archive directory");
    let bounds = ReputationFinalizedArchiveBounds::try_new(1 << 20, 64, 64 << 20)
        .expect("valid concurrent bounds");
    let archive = Arc::new(open_archive(&directory, bounds));
    archive
        .insert(sample_projection(7, [0x71; 32]))
        .expect("seed archive");
    let barrier = Arc::new(Barrier::new(4));
    let mut workers = Vec::new();
    {
        let archive = Arc::clone(&archive);
        let barrier = Arc::clone(&barrier);
        workers.push(thread::spawn(move || {
            barrier.wait();
            for height in 8_u8..24 {
                archive
                    .insert(sample_projection(
                        u64::from(height),
                        [height.wrapping_mul(3); 32],
                    ))
                    .expect("append concurrent generation");
            }
        }));
    }
    for _ in 0..3 {
        let archive = Arc::clone(&archive);
        let barrier = Arc::clone(&barrier);
        workers.push(thread::spawn(move || {
            barrier.wait();
            for _ in 0..64 {
                let projection = archive
                    .latest_at_or_before(&ChainId::from("reputation-test-chain"), u64::MAX)
                    .expect("read synchronized index")
                    .expect("archive remains non-empty");
                projection.validate().expect("read one complete generation");
            }
        }));
    }
    for worker in workers {
        worker.join().expect("archive worker completed");
    }
    assert_eq!(archive.health_generation().expect("final generation"), 17);
}

#[test]
fn startup_removes_direct_crash_staged_files() {
    let directory = tempdir().expect("create archive directory");
    let staged_path = {
        let archive = open_archive(&directory, bounds());
        let path = archive.anchors.join(".staged-interrupted-anchor");
        drop(archive);
        path
    };
    fs::write(&staged_path, b"partial canonical artifact").expect("write staged crash file");
    let reopened = open_archive(&directory, bounds());
    assert!(!staged_path.exists());
    assert!(matches!(
        reopened.health_generation(),
        Err(ReputationFinalizedArchiveError::ArchiveUnavailable { .. })
    ));
}

#[cfg(unix)]
#[test]
fn startup_recovers_a_stage_linked_to_one_canonical_policy_target() {
    use std::os::unix::fs::MetadataExt as _;

    let directory = tempdir().expect("create archive directory");
    let projection = sample_projection(7, [0x71; 32]);
    let archive = open_archive(&directory, bounds());
    let policy = PersistedReputationAuthorityPolicyV1::try_new(projection.authority_policy.clone())
        .expect("construct persisted policy");
    let bytes = encode_bounded_artifact(&policy, bounds()).expect("encode persisted policy");
    let staged = archive.policies.join(".staged-linked-policy-crash");
    let target = archive
        .policies
        .join(policy_file_name(policy.record_digest));
    drop(archive);

    fs::write(&staged, bytes).expect("write linked staged policy");
    fs::hard_link(&staged, &target).expect("link canonical policy target");
    assert_eq!(
        fs::metadata(&staged).expect("read staged metadata").nlink(),
        2
    );

    let reopened = open_archive(&directory, bounds());
    assert!(!staged.exists());
    assert_eq!(
        fs::metadata(&target)
            .expect("read recovered target metadata")
            .nlink(),
        1
    );
    let index = reopened.read_index().expect("read recovered index");
    assert_eq!(index.anchor_count, 0);
    assert_eq!(index.policy_count, 1);
    assert!(index.policies.contains_key(&policy.record_digest));
}

#[cfg(unix)]
#[test]
fn descriptor_relative_publication_resists_directory_substitution() {
    use std::os::unix::fs::symlink;

    for substitute_before_create in [true, false] {
        let directory = tempdir().expect("create archive directory");
        let external_guard = tempdir().expect("create replacement directory");
        let external =
            fs::canonicalize(external_guard.path()).expect("canonicalize replacement directory");
        let archive = open_archive(&directory, bounds());
        let phase = if substitute_before_create {
            "before-create"
        } else {
            "before-link"
        };
        let target_name = format!("{phase}.anchor.to");
        let target = archive.anchors.join(&target_name);
        let moved = archive.root.join(format!("anchors-bound-{phase}"));
        let substitute = || {
            fs::rename(&archive.anchors, &moved).expect("move bound archive directory");
            symlink(&external, &archive.anchors).expect("substitute archive directory");
        };

        let result = if substitute_before_create {
            publish_immutable_bytes_unix_with_hooks(
                &archive.anchors,
                archive.anchors_identity,
                &target,
                target.file_name().expect("target name"),
                phase.as_bytes(),
                substitute,
                || {},
            )
        } else {
            publish_immutable_bytes_unix_with_hooks(
                &archive.anchors,
                archive.anchors_identity,
                &target,
                target.file_name().expect("target name"),
                phase.as_bytes(),
                || {},
                substitute,
            )
        };
        result.expect("descriptor-relative publication survives path substitution");
        assert_eq!(
            fs::read(moved.join(&target_name)).expect("read bound publication"),
            phase.as_bytes()
        );
        assert!(
            !external.join(&target_name).exists(),
            "replacement namespace must remain untouched"
        );
    }
}

#[cfg(unix)]
#[test]
fn descriptor_relative_publication_is_no_clobber_and_cleans_staging() {
    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let target = archive.anchors.join("no-clobber.anchor.to");
    let original = [0x41; 32];

    publish_immutable_bytes(
        &archive.anchors,
        archive.anchors_identity,
        &target,
        &original,
    )
    .expect("publish original artifact");
    publish_immutable_bytes(
        &archive.anchors,
        archive.anchors_identity,
        &target,
        &original,
    )
    .expect("accept byte-identical publication");
    assert!(matches!(
        publish_immutable_bytes(
            &archive.anchors,
            archive.anchors_identity,
            &target,
            &[0x42; 32],
        ),
        Err(ReputationFinalizedArchiveError::InvalidStorage { .. })
    ));
    assert_eq!(fs::read(&target).expect("read immutable target"), original);
    assert_eq!(
        fs::read_dir(&archive.anchors)
            .expect("read archive directory")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with(STAGED_FILE_PREFIX))
            })
            .count(),
        0
    );
}

#[cfg(windows)]
#[test]
fn unsupported_publication_fails_before_any_path_mutation() {
    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let target = archive.anchors.join("unsupported.anchor.to");

    assert!(matches!(
        publish_immutable_bytes(
            &archive.anchors,
            archive.anchors_identity,
            &target,
            b"must not be written",
        ),
        Err(ReputationFinalizedArchiveError::UnsupportedPlatform { .. })
    ));
    assert!(!target.exists());
    assert_directory_entry_count(&archive.anchors, "read archive directory", 0);
}

#[test]
fn storage_root_rejects_relative_parent_and_symlink_ancestry() {
    assert!(matches!(
        ReputationFinalizedArchive::try_open("relative/archive", bounds()),
        Err(ReputationFinalizedArchiveError::InvalidStorage { .. })
    ));
    let directory = tempdir().expect("create archive directory");
    let root = archive_root(&directory);
    assert!(matches!(
        ReputationFinalizedArchive::try_open(
            root.join("child").join("..").join("archive"),
            bounds(),
        ),
        Err(ReputationFinalizedArchiveError::InvalidStorage { .. })
    ));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let direct = root.join("direct");
        fs::create_dir(&direct).expect("create direct ancestor");
        let alias = root.join("alias");
        symlink(&direct, &alias).expect("create ancestor symlink");
        assert!(matches!(
            ReputationFinalizedArchive::try_open(alias.join("archive"), bounds()),
            Err(ReputationFinalizedArchiveError::InvalidStorage { .. })
        ));
    }
}

#[test]
fn persisted_record_is_byte_canonical_norito() {
    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let projection = sample_projection(7, [0x71; 32]);
    archive
        .insert(projection.clone())
        .expect("insert projection");
    let bytes = fs::read(
        archive
            .record_path(&projection.key)
            .expect("derive record path"),
    )
    .expect("read canonical record");
    let decoded: PersistedReputationFinalizedAnchorV1 =
        decode_from_bytes_with_limits(&bytes, bounds().decode_limits())
            .expect("decode canonical record");
    assert_eq!(
        norito::to_bytes(&decoded).expect("re-encode canonical record"),
        bytes
    );
    assert_eq!(decoded.manifest.key, projection.key);
    assert_eq!(
        decoded.manifest.high_water_marks,
        ReputationFeedHighWaterMarksV1::default()
    );
    assert_eq!(decoded.manifest.journal_source_head_count, 0);
    assert_eq!(
        decoded.manifest.journal_source_head_root,
        journal_prefix_source_head_root(&[]).expect("digest empty source-head set")
    );
    assert_eq!(decoded.delta, ReputationFinalizedAnchorDeltaV1::default());
}
