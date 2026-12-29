#[test]
fn decode_budget_accepts_exact_wire_limit_and_rejects_one_byte_over() {
    assert_eq!(
        frame_decode_allocation_budget(usize::MAX),
        None,
        "allocation-budget arithmetic must fail closed instead of saturating"
    );
    let frame =
        QueuePlanJournalFrameV4::Put(record_with_message("decode-budget", "x".repeat(256 * 1024)));
    let payload = norito::encode_canonical(&frame).expect("encode large canonical frame payload");
    let payload_len = u64::try_from(payload.len()).expect("payload length fits u64");
    let exact_limits = QueuePlanJournalLimits::new(1, payload_len, TEST_MAX_BYTES, 1);
    let configured_element_budget = payload
        .len()
        .saturating_mul(FRAME_DECODE_ELEMENT_AMPLIFICATION_LIMIT);
    let configured_allocation_budget =
        frame_decode_allocation_budget(payload.len()).expect("fixture allocation budget");
    let (minimum_element_budget, minimum_allocation_budget) = minimum_decode_budgets(&payload);
    assert!(
        configured_element_budget >= minimum_element_budget,
        "configured element budget {configured_element_budget} is below measured canonical minimum {minimum_element_budget}"
    );
    assert!(
        configured_element_budget.saturating_sub(minimum_element_budget) <= payload.len(),
        "configured element budget {configured_element_budget} must remain within one frame ({}) of the measured minimum {minimum_element_budget}",
        payload.len()
    );
    assert!(
        configured_allocation_budget >= minimum_allocation_budget,
        "configured allocation budget {configured_allocation_budget} is below measured canonical minimum {minimum_allocation_budget}"
    );
    assert!(
        configured_allocation_budget.saturating_sub(minimum_allocation_budget)
            <= payload
                .len()
                .saturating_add(FRAME_DECODE_ALLOCATION_FIXED_OVERHEAD_BYTES),
        "configured allocation budget {configured_allocation_budget} must remain within one frame plus fixed metadata overhead ({}) of the measured minimum {minimum_allocation_budget}",
        payload
            .len()
            .saturating_add(FRAME_DECODE_ALLOCATION_FIXED_OVERHEAD_BYTES)
    );

    assert_eq!(
        decode_frame(&payload, exact_limits).expect("decode at exact configured wire limit"),
        frame
    );

    let one_byte_under = QueuePlanJournalLimits::new(1, payload_len - 1, TEST_MAX_BYTES, 1);
    let error = decode_frame(&payload, one_byte_under)
        .expect_err("one byte above the configured frame limit must fail before decode");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .contains("exceeds the configured frame limit")
    );
}

#[test]
fn decode_budget_covers_maximum_allocation_dense_instruction_vector() {
    const CALIBRATION_INSTRUCTION_COUNT: usize = 4_096;

    let calibration_instructions =
        std::iter::repeat_with(|| InstructionBox::from(Log::new(Level::INFO, String::new())))
            .take(CALIBRATION_INSTRUCTION_COUNT);
    let calibration_frame = QueuePlanJournalFrameV4::Put(record_with_instructions(
        "allocation-calibration",
        calibration_instructions,
    ));
    let calibration_payload =
        norito::encode_canonical(&calibration_frame).expect("encode allocation calibration frame");
    let configured_element_budget = calibration_payload
        .len()
        .checked_mul(FRAME_DECODE_ELEMENT_AMPLIFICATION_LIMIT)
        .expect("calibration element budget");
    let configured_allocation_budget = frame_decode_allocation_budget(calibration_payload.len())
        .expect("calibration allocation budget");
    let (minimum_element_budget, minimum_allocation_budget) =
        minimum_decode_budgets(&calibration_payload);

    assert!(
        configured_element_budget >= minimum_element_budget,
        "configured element budget {configured_element_budget} is below the allocation-dense minimum {minimum_element_budget} for {CALIBRATION_INSTRUCTION_COUNT} instructions and {} wire bytes",
        calibration_payload.len()
    );
    assert!(
        configured_allocation_budget >= minimum_allocation_budget,
        "configured allocation budget {configured_allocation_budget} is below the allocation-dense minimum {minimum_allocation_budget} for {CALIBRATION_INSTRUCTION_COUNT} instructions and {} wire bytes",
        calibration_payload.len()
    );

    let instruction_count =
        usize::try_from(iroha_config::parameters::defaults::transaction::max_instructions().get())
            .expect("default transaction instruction limit fits usize");
    assert_eq!(
        instruction_count, 100_000,
        "fixture must track the production admission maximum"
    );
    let instructions =
        std::iter::repeat_with(|| InstructionBox::from(Log::new(Level::INFO, String::new())))
            .take(instruction_count);
    let frame =
        QueuePlanJournalFrameV4::Put(record_with_instructions("allocation-dense", instructions));
    let payload = norito::encode_canonical(&frame).expect("encode allocation-dense frame");
    let payload_len = u64::try_from(payload.len()).expect("payload length fits u64");
    let exact_limits = QueuePlanJournalLimits::new(
        1,
        payload_len,
        payload_len
            .checked_add(FRAME_HEADER_BYTES)
            .and_then(|bytes| bytes.checked_add(FRAME_TRAILER_BYTES))
            .expect("fixture framed length fits u64"),
        1,
    );
    assert_eq!(
        decode_frame(&payload, exact_limits)
            .expect("decode allocation-dense frame at configured limits"),
        frame
    );
}

#[test]
fn compressed_frame_is_rejected_before_owned_decompression() {
    let frame = QueuePlanJournalFrameV4::Put(record_with_message(
        "compressed-frame",
        "z".repeat(2 * 1024 * 1024),
    ));
    let canonical = norito::encode_canonical(&frame).expect("encode canonical frame");
    let compressed =
        norito::to_compressed_bytes(&frame, Some(norito::CompressionConfig::default()))
            .expect("compress frame");
    assert!(
        compressed.len().saturating_mul(16) < canonical.len(),
        "fixture must have decompression amplification"
    );
    let limits = QueuePlanJournalLimits::new(
        1,
        u64::try_from(compressed.len()).expect("compressed length fits u64"),
        TEST_MAX_BYTES,
        1,
    );
    let error = decode_frame(&compressed, limits).expect_err("compressed journal frame must fail");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error.to_string().contains("unsupported compression"),
        "compressed input must fail during the uncompressed archive preflight: {error}"
    );
}

#[test]
fn replay_rejects_exactly_one_distinct_identity_above_live_bound() {
    let (_dir, path) = temp_journal("live-bound.norito");
    {
        let mut journal = QueuePlanJournal::open_with_limits(&path, limits(2), true).expect("open");
        for label in ["one", "two"] {
            journal
                .put_deferred_flush(record(label))
                .expect("append bounded record");
        }
        journal.sync_all_with_parent().expect("sync");
    }

    let journal = QueuePlanJournal::open_with_limits(&path, limits(1), true).expect("reopen");
    let error = journal
        .prepare_replay()
        .err()
        .expect("max + 1 distinct identities must fail");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .contains("distinct live-record reconstruction limit exceeded"),
        "unexpected bound error: {error}"
    );
}

#[test]
fn replay_rejects_transient_distinct_identity_amplification_even_if_final_set_is_small() {
    let (_dir, path) = temp_journal("transient-live-prefix.norito");
    let records = (0..16)
        .map(|index| record(&format!("transient-{index}")))
        .collect::<Vec<_>>();
    {
        let mut journal =
            QueuePlanJournal::open_with_limits(&path, limits(records.len()), true).expect("open");
        for record in &records {
            journal
                .put_deferred_flush(record.clone())
                .expect("append transient owner");
        }
        journal
            .remove_many_deferred_flush(exact_removals(
                &records[..records.len() - 1],
                "hash transient claim",
            ))
            .expect("append delayed tombstones");
        journal.sync_all_with_parent().expect("sync fixture");
    }

    let journal = QueuePlanJournal::open_with_limits(&path, limits(1), true).expect("reopen");
    let error = journal
        .prepare_replay()
        .err()
        .expect("transient reconstruction amplification must fail");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .contains("distinct live-record reconstruction limit exceeded"),
        "unexpected transient-bound error: {error}"
    );
}

#[test]
fn replay_allows_long_put_remove_history_with_bounded_live_cardinality() {
    let (_dir, path) = temp_journal("bounded-long-history.norito");
    let mut journal = QueuePlanJournal::open_with_limits(&path, limits(1), true).expect("open");
    for index in 0..64 {
        let historical = record(&format!("historical-{index}"));
        journal
            .put_deferred_flush(historical.clone())
            .expect("append historical Put");
        journal
            .remove_many_deferred_flush([exact_removal(&historical, "hash historical claim")])
            .expect("append matching historical Remove");
    }
    let live = record("long-history-live");
    journal
        .put_deferred_flush(live.clone())
        .expect("append final live owner");
    journal.sync_all_with_parent().expect("sync history");

    let replayed = replay_records(&journal, "replay bounded history");
    assert_eq!(replayed, vec![live]);
}

#[test]
fn replay_same_entrypoint_replacements_do_not_grow_cardinality_and_stale_remove_is_ignored() {
    let (_dir, path) = temp_journal("same-entrypoint-replacements.norito");
    let original = record("same-entrypoint");
    let mut latest = original.clone();
    let mut journal = QueuePlanJournal::open_with_limits(&path, limits(1), true).expect("open");
    journal
        .put_deferred_flush(original.clone())
        .expect("append original plan");
    for route in 1..=128 {
        latest = with_single_route(original.clone(), route, route.saturating_add(1_000));
        journal
            .put_deferred_flush(latest.clone())
            .expect("append same-entrypoint replacement");
    }
    journal
        .remove_many_deferred_flush([exact_removal(&original, "hash original claim")])
        .expect("append stale original-plan Remove");
    journal.sync_all_with_parent().expect("sync replacements");

    assert_eq!(
        journal.replay().expect("replay latest replacement"),
        vec![latest],
        "a stale plan-specific Remove must not delete the latest plan for the same entrypoint"
    );
}

#[test]
fn replacement_preserves_original_fifo_ownership_through_compaction_and_reopen() {
    let (_dir, path) = temp_journal("replacement-fifo-compaction.norito");
    let first = record("replacement-fifo-first");
    let second = record("replacement-fifo-second");
    let replacement = with_single_route(first.clone(), 17, 29);
    let compact_limits = QueuePlanJournalLimits::new(
        u64::try_from(raw_bootstrap_frame().len()).expect("bootstrap length"),
        TEST_MAX_BYTES,
        TEST_MAX_BYTES,
        2,
    );
    let mut journal =
        QueuePlanJournal::open_with_limits(&path, compact_limits, true).expect("open");
    for record in [&first, &second, &replacement] {
        journal
            .put_deferred_flush(record.clone())
            .expect("append FIFO fixture");
    }
    journal.sync_all_with_parent().expect("sync FIFO fixture");

    assert_eq!(
        journal.replay().expect("replay before compaction"),
        vec![replacement.clone(), second.clone()],
        "replacing A after B must preserve A's original ownership position"
    );
    journal
        .compact_if_needed()
        .expect("compact replacement history");
    assert_eq!(
        read_frames(&path, compact_limits).expect("read compacted FIFO frames"),
        vec![
            QueuePlanJournalFrameV4::Put(replacement.clone()),
            QueuePlanJournalFrameV4::Put(second.clone()),
        ]
    );
    drop(journal);

    let reopened = QueuePlanJournal::open_with_limits(&path, compact_limits, true).expect("reopen");
    let replayed = replay_records(&reopened, "replay compacted FIFO history");
    assert_eq!(replayed, vec![replacement, second]);
}

#[test]
fn matching_remove_ends_ownership_before_same_entrypoint_is_reinserted() {
    let (_dir, path) = temp_journal("replacement-fifo-remove-reinsert.norito");
    let first = record("replacement-remove-first");
    let second = record("replacement-remove-second");
    let replacement = with_single_route(first.clone(), 31, 37);
    let reinserted = with_single_route(first.clone(), 41, 43);
    let mut journal = QueuePlanJournal::open_with_limits(&path, limits(2), true).expect("open");
    for record in [&first, &second, &replacement] {
        journal
            .put_deferred_flush(record.clone())
            .expect("append ownership fixture");
    }
    journal
        .remove_many_deferred_flush([exact_removal(&replacement, "hash replacement claim")])
        .expect("remove latest ownership");
    journal
        .put_deferred_flush(reinserted.clone())
        .expect("reinsert same entrypoint");
    journal
        .sync_all_with_parent()
        .expect("sync ownership fixture");

    assert_eq!(
        journal.replay().expect("replay reset ownership"),
        vec![second, reinserted],
        "a Put after a matching Remove acquires a new FIFO ownership position"
    );
}

// Replay, compaction, and storage-identity tests retain the parent test path.
include!("../../plan_journal_replay_tests.rs");
