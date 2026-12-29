#[test]
fn local_cache_failure_after_sealing_poisons_without_advancing_memory() {
    let temp = TempDir::new().expect("tempdir");
    let runtime = Arc::new(TestJournalCheckpointRuntime::new());
    let outbox = open_initialized_sealed_producer_outbox(
        temp.path(),
        producer_policy(),
        Arc::clone(&runtime),
    );
    let sealed_before = runtime.latest().expect("sealed head before local failure");
    let state_before = {
        let state = outbox.state.lock().expect("producer state");
        (
            state.checkpoint.clone(),
            state.fingerprint,
            state.mutation_generation,
            state.sealed_record.clone(),
        )
    };
    fs::write(
        temp.path()
            .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1),
        b"concurrent-local-cache",
    )
    .expect("replace local cache behind runtime");
    let terminal = verified_por(0xD5);

    assert_eq!(
        outbox.enqueue_payload(
            provider(7),
            terminal.decided_at_unix_ms,
            ReputationJournalPayloadV1::PorTerminal(terminal),
        ),
        Err(ReputationRuntimeError::JournalCheckpointLocalCacheFailed)
    );
    let state = outbox
        .state
        .lock()
        .expect("producer state after local failure");
    assert_eq!(
        (
            state.checkpoint.clone(),
            state.fingerprint,
            state.mutation_generation,
            state.sealed_record.clone(),
        ),
        state_before
    );
    drop(state);
    assert_ne!(runtime.latest().as_ref(), Some(&sealed_before));
    assert!(matches!(
        outbox.status(),
        Err(ReputationRuntimeError::CheckpointDurabilityUncertain)
    ));
}

#[test]
fn identical_terminal_empty_scans_do_not_rewrite_checkpoint() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = open_initialized_producer_outbox(temp.path(), producer_policy());
    let page = ReputationJournalFinalizedEventPageV1 {
        finalized_cursor: ReputationJournalFinalizedCursorV1 {
            height: 10,
            block_hash: [0xD4; 32],
            finalized_at_unix_ms: FINALIZED_AT_MS.saturating_add(100),
        },
        events: Vec::new(),
        has_more: false,
        next_after: None,
    };
    outbox
        .reconcile_finalized_journal_page(page.clone())
        .expect("first terminal scan");
    let durable_before = durable_journal_checkpoint_snapshot(temp.path(), &outbox);
    let (generation_before, store_calls_before) = {
        let state = outbox.state.lock().expect("producer state");
        (
            state.mutation_generation,
            outbox.store_commit_calls.load(Ordering::Relaxed),
        )
    };

    outbox
        .reconcile_finalized_journal_page(page.clone())
        .expect("first exact empty replay");
    outbox
        .reconcile_finalized_journal_page(page)
        .expect("second exact empty replay");

    assert_eq!(
        durable_journal_checkpoint_snapshot(temp.path(), &outbox),
        durable_before
    );
    let state = outbox.state.lock().expect("producer state after replays");
    assert_eq!(state.mutation_generation, generation_before);
    assert_eq!(
        outbox.store_commit_calls.load(Ordering::Relaxed),
        store_calls_before
    );
}

#[test]
fn exhausted_mutation_generation_rejects_real_change_without_store_call() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = open_initialized_producer_outbox(temp.path(), producer_policy());
    {
        let mut state = outbox.state.lock().expect("producer state");
        state.mutation_generation = u64::MAX;
    }
    let durable_before = durable_journal_checkpoint_snapshot(temp.path(), &outbox);
    let (checkpoint_before, fingerprint_before, store_calls_before) = {
        let state = outbox.state.lock().expect("producer state");
        (
            state.checkpoint.clone(),
            state.fingerprint,
            outbox.store_commit_calls.load(Ordering::Relaxed),
        )
    };
    let terminal = verified_por(0x65);

    assert!(matches!(
        outbox.enqueue_payload(
            provider(7),
            terminal.decided_at_unix_ms,
            ReputationJournalPayloadV1::PorTerminal(terminal),
        ),
        Err(ReputationRuntimeError::JournalMutationGenerationExhausted)
    ));
    assert_eq!(
        durable_journal_checkpoint_snapshot(temp.path(), &outbox),
        durable_before
    );
    let state = outbox
        .state
        .lock()
        .expect("producer state after exhaustion");
    assert_eq!(state.checkpoint, checkpoint_before);
    assert_eq!(state.fingerprint, fingerprint_before);
    assert_eq!(state.mutation_generation, u64::MAX);
    assert_eq!(
        outbox.store_commit_calls.load(Ordering::Relaxed),
        store_calls_before
    );
}

#[test]
fn source_replay_rejects_views_behind_or_forked_from_observed_finality() {
    let temp = TempDir::new().expect("tempdir");
    let policy = producer_policy();
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        policy.clone(),
    ));
    let observed_hash = [0xD5; 32];
    let observed_at = FINALIZED_AT_MS.saturating_add(1_000);
    reconcile_empty_journal(&outbox, 10, observed_hash, observed_at);

    for (view, marker, expected) in [
        (
            source_finalized_view_at(9, [0xD3; 32], observed_at.saturating_sub(1), None),
            0x66,
            ReputationRuntimeError::FinalizedRollback,
        ),
        (
            source_finalized_view_at(10, [0xD6; 32], observed_at, None),
            0x67,
            ReputationRuntimeError::FinalizedFork,
        ),
        (
            source_finalized_view_at(10, observed_hash, observed_at.saturating_add(1), None),
            0x68,
            ReputationRuntimeError::FinalizedFork,
        ),
    ] {
        assert_source_replay_rejected_without_mutation(
            temp.path(),
            &outbox,
            view,
            marker,
            expected,
        );
    }

    drop(outbox);
    let restored = Arc::new(
        ReputationJournalProducerOutboxV1::open(temp.path(), policy)
            .expect("restore observed finality"),
    );
    for (view, marker, expected) in [
        (
            source_finalized_view_at(9, [0xD3; 32], observed_at.saturating_sub(1), None),
            0x69,
            ReputationRuntimeError::FinalizedRollback,
        ),
        (
            source_finalized_view_at(10, [0xD6; 32], observed_at, None),
            0x6A,
            ReputationRuntimeError::FinalizedFork,
        ),
        (
            source_finalized_view_at(10, observed_hash, observed_at.saturating_add(1), None),
            0x6B,
            ReputationRuntimeError::FinalizedFork,
        ),
    ] {
        assert_source_replay_rejected_without_mutation(
            temp.path(),
            &restored,
            view,
            marker,
            expected,
        );
    }
}

#[test]
fn por_source_lookup_rejects_authoritative_material_conflict_without_mutation() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let terminal = verified_por(0x14);
    let conflicting = finalized_journal_event(
        1,
        10,
        [0xB7; 32],
        0,
        por_journal_entry(provider(8), terminal.clone()),
    );
    let query = scripted_source_query(Ok(source_finalized_view(Some(conflicting))));
    let producer = por_producer_with_query(Arc::clone(&outbox), query);
    let before = outbox.status().expect("status before conflict");

    assert!(matches!(
        producer.enqueue_terminal(provider(7), terminal),
        Err(ReputationRuntimeError::JournalSourceConflict)
    ));
    assert_eq!(outbox.status().expect("status after conflict"), before);
}

#[test]
fn por_source_lookup_rejects_provider_drift_without_mutation() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let query = scripted_source_query(Ok(source_finalized_view(None)));
    query.drift_after_lookup.store(true, Ordering::Release);
    let producer = por_producer_with_query(Arc::clone(&outbox), query);
    let before = outbox.status().expect("status before drift");

    assert!(matches!(
        producer.enqueue_terminal(provider(7), verified_por(0x15)),
        Err(ReputationRuntimeError::RuntimeBindingChanged)
    ));
    assert_eq!(outbox.status().expect("status after drift"), before);
}

#[test]
fn authenticated_stream_token_replays_compacted_history_and_rejects_substitution() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let initial = stream_token_producer(Arc::clone(&outbox));
    let first = counted_token(0x31, 0x41);
    let first_event_id = match initial
        .enqueue_authenticated_validation(provider(9), first)
        .expect("first externally sequenced outcome")
    {
        StreamTokenReputationAdmissionOutcomeV1::Enqueued(
            ReputationJournalEnqueueOutcomeV1::Inserted { event_id },
        ) => event_id,
        other => panic!("unexpected first admission: {other:?}"),
    };
    let mut second = counted_token(0x31, 0x42);
    second.binding.gateway_sequence = 2;
    initial
        .enqueue_authenticated_validation(provider(9), second)
        .expect("new gateway head");

    let first_entry = {
        let mut state = outbox.state.lock().expect("producer state");
        let position = state
            .checkpoint
            .pending
            .iter()
            .position(|delivery| delivery.entry.event_id == first_event_id)
            .expect("first pending row");
        let entry = state.checkpoint.pending.remove(position).entry;
        state
            .checkpoint
            .stream_token_gateway_admissions
            .retain(|admission| admission.event_id != first_event_id);
        state.mutation_generation = state
            .mutation_generation
            .checked_add(1)
            .expect("test mutation generation");
        entry
    };
    let finalized = finalized_journal_event(1, 10, [0xB7; 32], 0, first_entry);
    let query = scripted_source_query(Ok(source_finalized_view(Some(finalized))));
    let producer = stream_token_producer_with_query(Arc::clone(&outbox), query);

    assert_eq!(
        producer
            .enqueue_authenticated_validation(provider(9), first)
            .expect("authoritative replay after local suffix compaction"),
        StreamTokenReputationAdmissionOutcomeV1::Enqueued(
            ReputationJournalEnqueueOutcomeV1::ExactReplay {
                event_id: first_event_id,
            },
        )
    );
    let mut substituted = first;
    substituted.binding.request_context_digest[0] ^= 1;
    assert_eq!(
        producer.enqueue_authenticated_validation(provider(9), substituted),
        Err(ReputationRuntimeError::JournalSourceConflict)
    );
    let state = outbox.state.lock().expect("producer state after replay");
    assert_eq!(state.checkpoint.pending.len(), 1);
    assert_eq!(
        state.checkpoint.stream_token_gateway_heads[0]
            .binding
            .gateway_sequence,
        2
    );
}

#[test]
fn authenticated_stream_token_rejects_finalized_query_provider_drift_without_mutation() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let query = scripted_source_query(Ok(source_finalized_view(None)));
    query.drift_after_lookup.store(true, Ordering::Release);
    let producer = stream_token_producer_with_query(Arc::clone(&outbox), query);
    let before = outbox.status().expect("status before drift");

    assert_eq!(
        producer.enqueue_authenticated_validation(provider(9), counted_token(0x32, 0x43)),
        Err(ReputationRuntimeError::RuntimeBindingChanged)
    );
    assert_eq!(outbox.status().expect("status after drift"), before);
}

#[test]
fn por_source_lookup_external_failure_does_not_mutate_outbox() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let failure = ReputationExternalFailureV1::try_new([0xE7; 32]).expect("failure");
    let query = scripted_source_query(Err(failure));
    let producer = por_producer_with_query(Arc::clone(&outbox), query);
    let before = outbox.status().expect("status before failure");

    assert_eq!(
        producer.enqueue_terminal(provider(7), verified_por(0x16)),
        Err(ReputationRuntimeError::External(failure))
    );
    assert_eq!(outbox.status().expect("status after failure"), before);
}

#[test]
fn por_source_lookup_malformed_response_does_not_mutate_outbox() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let malformed = finalized_journal_event(
        1,
        10,
        [0xB7; 32],
        0,
        por_journal_entry(provider(7), verified_por(0x18)),
    );
    let query = scripted_source_query(Ok(source_finalized_view(Some(malformed))));
    let producer = por_producer_with_query(Arc::clone(&outbox), query);
    let before = outbox.status().expect("status before malformed response");

    assert!(matches!(
        producer.enqueue_terminal(provider(7), verified_por(0x17)),
        Err(ReputationRuntimeError::InvalidQueryPage)
    ));
    assert_eq!(
        outbox.status().expect("status after malformed response"),
        before
    );
}

#[test]
fn counted_token_adapter_filters_unattributable_attempts() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let producer = stream_token_producer(outbox.clone());
    assert_eq!(
        producer
            .enqueue_authenticated_validation(provider(9), excluded_token(1))
            .expect("valid excluded token"),
        StreamTokenReputationAdmissionOutcomeV1::NotCounted
    );
    assert!(outbox.pending(8).expect("pending").is_empty());
    assert_eq!(
        producer
            .enqueue_authenticated_validation(provider(8), excluded_token(1))
            .expect("exact excluded replay ignores unattributable provider input"),
        StreamTokenReputationAdmissionOutcomeV1::NotCounted
    );
    let mut substituted_excluded = excluded_token(1);
    substituted_excluded.binding.request_context_digest[0] ^= 1;
    assert_eq!(
        producer
            .enqueue_authenticated_validation(provider(9), substituted_excluded)
            .expect("excluded material never enters durable sequence state"),
        StreamTokenReputationAdmissionOutcomeV1::NotCounted
    );
    {
        let state = outbox.state.lock().expect("producer state");
        assert!(state.checkpoint.stream_token_gateway_heads.is_empty());
        assert!(state.checkpoint.stream_token_gateway_admissions.is_empty());
    }

    let token_source_time_unix_ms = FINALIZED_AT_MS - 125;
    let mut token = counted_token(2, 3);
    token.validated_at_unix_ms = token_source_time_unix_ms;
    let StreamTokenReputationAdmissionOutcomeV1::Enqueued(
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id },
    ) = producer
        .enqueue_authenticated_validation(provider(9), token)
        .expect("counted token")
    else {
        panic!("counted token must enter the native outbox exactly once");
    };
    assert_eq!(outbox.pending(8).expect("pending").len(), 1);
    let submission = outbox
        .begin_submission(
            event_id,
            ReputationFinalizedIdentityV1 {
                height: 10,
                block_hash: [0x79; 32],
            },
        )
        .expect("begin counted-token submission");
    let ReputationJournalAppendInstructionV1::StreamToken(instruction) = submission.instruction
    else {
        panic!("counted-token producer must emit only the native token append");
    };
    assert_eq!(
        instruction.entry().source_time_unix_ms,
        token_source_time_unix_ms
    );
    let ReputationJournalPayloadV1::StreamTokenValidation(outcome) =
        &instruction.entry().payload
    else {
        panic!("token append must retain the typed observation");
    };
    assert_eq!(outcome.validated_at_unix_ms, token_source_time_unix_ms);
}

#[test]
fn finalized_excluded_tokens_never_create_or_advance_gateway_admissions() {
    let temp = TempDir::new().expect("tempdir");
    let policy = producer_policy();
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        policy.clone(),
    ));
    let gateway_id = [0x91; 32];
    let mut excluded_before = excluded_token(0x91);
    excluded_before.binding.gateway_id = gateway_id;
    let mut counted = counted_token(0x91, 0x62);
    counted.binding.gateway_sequence = 2;
    let counted_event_id = stream_token_entry(counted).event_id;
    let mut excluded_after = excluded_token(0x91);
    excluded_after.binding.gateway_id = gateway_id;
    excluded_after.binding.gateway_sequence = 3;
    excluded_after.binding.request_context_digest = [0x63; 32];
    let block_hash = [0xA8; 32];
    outbox
        .reconcile_finalized_journal_page(ReputationJournalFinalizedEventPageV1 {
            finalized_cursor: ReputationJournalFinalizedCursorV1 {
                height: 10,
                block_hash,
                finalized_at_unix_ms: FINALIZED_AT_MS.saturating_add(100),
            },
            events: vec![
                finalized_journal_event(
                    1,
                    10,
                    block_hash,
                    0,
                    stream_token_entry(excluded_before),
                ),
                finalized_journal_event(2, 10, block_hash, 1, stream_token_entry(counted)),
                finalized_journal_event(
                    3,
                    10,
                    block_hash,
                    2,
                    stream_token_entry(excluded_after),
                ),
            ],
            has_more: false,
            next_after: None,
        })
        .expect("reconcile counted and excluded finalized rows");
    {
        let state = outbox.state.lock().expect("producer state");
        assert_eq!(state.checkpoint.observed.len(), 3);
        assert_eq!(state.checkpoint.stream_token_gateway_heads.len(), 1);
        assert_eq!(state.checkpoint.stream_token_gateway_admissions.len(), 1);
        let head = state
            .checkpoint
            .stream_token_gateway_heads
            .first()
            .expect("counted gateway head");
        let _: ReputationJournalEventIdV1 = head.event_id;
        assert_eq!(head.binding.gateway_sequence, 2);
        assert_eq!(head.event_id, counted_event_id);
        let retained = state
            .checkpoint
            .stream_token_gateway_admissions
            .first()
            .expect("counted replay admission");
        assert_eq!(retained.binding, counted.binding);
        assert_eq!(retained.entry.event_id, counted_event_id);
    }
    drop(outbox);
    let restored = ReputationJournalProducerOutboxV1::open(temp.path(), policy)
        .expect("restore excluded-safe checkpoint");
    let state = restored.state.lock().expect("restored producer state");
    assert_eq!(
        state
            .checkpoint
            .stream_token_gateway_heads
            .first()
            .expect("restored counted head")
            .binding
            .gateway_sequence,
        2
    );
    assert_eq!(state.checkpoint.stream_token_gateway_admissions.len(), 1);
}

#[test]
fn late_finalization_retains_repeated_context_by_consensus_gateway_sequence() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let gateway_id = [0x92; 32];
    let repeated_context = [0x64; 32];
    let mut later_gateway_sequence = counted_token(0x92, 0x64);
    later_gateway_sequence.binding.gateway_id = gateway_id;
    later_gateway_sequence.binding.gateway_sequence = 2;
    later_gateway_sequence.binding.request_context_digest = repeated_context;
    let later_gateway_entry = stream_token_entry(later_gateway_sequence);
    let later_gateway_event_id = later_gateway_entry.event_id;
    outbox
        .reconcile_finalized_journal_page(ReputationJournalFinalizedEventPageV1 {
            finalized_cursor: ReputationJournalFinalizedCursorV1 {
                height: 10,
                block_hash: [0xB8; 32],
                finalized_at_unix_ms: FINALIZED_AT_MS.saturating_add(100),
            },
            events: vec![finalized_journal_event(
                1,
                10,
                [0xB8; 32],
                0,
                later_gateway_entry,
            )],
            has_more: false,
            next_after: None,
        })
        .expect("reconcile sequence two before sequence one");

    let mut earlier_gateway_sequence = later_gateway_sequence;
    earlier_gateway_sequence.binding.gateway_sequence = 1;
    let earlier_gateway_entry = stream_token_entry(earlier_gateway_sequence);
    let earlier_gateway_event_id = earlier_gateway_entry.event_id;
    outbox
        .reconcile_finalized_journal_page(ReputationJournalFinalizedEventPageV1 {
            finalized_cursor: ReputationJournalFinalizedCursorV1 {
                height: 11,
                block_hash: [0xB9; 32],
                finalized_at_unix_ms: FINALIZED_AT_MS.saturating_add(200),
            },
            events: vec![finalized_journal_event(
                2,
                11,
                [0xB9; 32],
                0,
                earlier_gateway_entry,
            )],
            has_more: false,
            next_after: None,
        })
        .expect("late older gateway sequence with repeated context");
    {
        let state = outbox.state.lock().expect("producer state");
        assert_eq!(
            state
                .checkpoint
                .stream_token_gateway_admissions
                .iter()
                .map(|admission| (
                    admission.binding.gateway_sequence,
                    admission.binding.request_context_digest,
                ))
                .collect::<Vec<_>>(),
            vec![(1, repeated_context), (2, repeated_context)]
        );
        assert_eq!(
            state
                .checkpoint
                .stream_token_gateway_admissions
                .iter()
                .map(|admission| admission.event_id)
                .collect::<Vec<_>>(),
            vec![earlier_gateway_event_id, later_gateway_event_id]
        );
        let head = state
            .checkpoint
            .stream_token_gateway_heads
            .first()
            .expect("gateway head");
        assert_eq!(head.binding.gateway_sequence, 2);
        assert_eq!(head.event_id, later_gateway_event_id);
    }
}

#[test]
fn counted_validation_allocates_atomic_gateway_sequences_and_recovers() {
    let temp = TempDir::new().expect("tempdir");
    let policy = producer_policy();
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        policy.clone(),
    ));
    let producer = stream_token_producer(Arc::clone(&outbox));
    let gateway_id = [0x91; 32];

    let mut workers = Vec::new();
    for index in 0_u8..16 {
        let producer = producer.clone();
        workers.push(std::thread::spawn(move || {
            let context = counted_request_context(&format!("concurrent-nonce-{index:02}"));
            producer.enqueue_validation(
                gateway_id,
                &context,
                counted_validation(
                    FINALIZED_AT_MS - 500 + u64::from(index),
                    StreamTokenValidationStatusV1::Accepted,
                ),
            )
        }));
    }
    for worker in workers {
        assert!(matches!(
            worker.join().expect("join validation worker"),
            Ok(ReputationJournalEnqueueOutcomeV1::Inserted { .. })
        ));
    }

    let mut gateway_sequences = {
        let state = outbox.state.lock().expect("producer state");
        state
            .checkpoint
            .pending
            .iter()
            .filter_map(|delivery| {
                let ReputationJournalPayloadV1::StreamTokenValidation(outcome) =
                    &delivery.entry.payload
                else {
                    return None;
                };
                Some(outcome.binding.gateway_sequence)
            })
            .collect::<Vec<_>>()
    };
    gateway_sequences.sort_unstable();
    assert_eq!(gateway_sequences, (1_u64..=16).collect::<Vec<_>>());

    let (latest_context, earlier_context) = {
        let state = outbox.state.lock().expect("producer state");
        let latest = state
            .checkpoint
            .stream_token_gateway_heads
            .iter()
            .find(|head| head.binding.gateway_id == gateway_id)
            .expect("gateway head");
        let latest_context = state
            .checkpoint
            .pending
            .iter()
            .find_map(|delivery| {
                let ReputationJournalPayloadV1::StreamTokenValidation(outcome) =
                    &delivery.entry.payload
                else {
                    return None;
                };
                (outcome.binding == latest.binding).then(|| {
                    (
                        latest.binding.request_context_digest,
                        delivery.entry.event_id,
                    )
                })
            })
            .expect("latest pending gateway event");
        let earlier = state
            .checkpoint
            .pending
            .iter()
            .find_map(|delivery| {
                let ReputationJournalPayloadV1::StreamTokenValidation(outcome) =
                    &delivery.entry.payload
                else {
                    return None;
                };
                (outcome.binding.gateway_id == gateway_id && outcome.binding != latest.binding)
                    .then(|| {
                        (
                            outcome.binding.request_context_digest,
                            delivery.entry.event_id,
                            delivery.entry.clone(),
                        )
                    })
            })
            .expect("earlier pending gateway event");
        (latest_context, earlier)
    };
    let earlier_replay_context = (0_u8..16)
        .map(|index| counted_request_context(&format!("concurrent-nonce-{index:02}")))
        .find(|context| context.digest().ok() == Some(earlier_context.0))
        .expect("recover earlier exact request context");
    assert_eq!(
        producer
            .enqueue_validation(
                gateway_id,
                &earlier_replay_context,
                counted_validation(
                    FINALIZED_AT_MS + 200,
                    StreamTokenValidationStatusV1::Accepted,
                ),
            )
            .expect("non-head retry is retained"),
        ReputationJournalEnqueueOutcomeV1::ExactReplay {
            event_id: earlier_context.1
        }
    );
    outbox
        .reconcile_finalized_journal_page(ReputationJournalFinalizedEventPageV1 {
            finalized_cursor: ReputationJournalFinalizedCursorV1 {
                height: 10,
                block_hash: [0xA4; 32],
                finalized_at_unix_ms: FINALIZED_AT_MS + 220,
            },
            events: vec![ReputationJournalFinalizedEventV1 {
                sequence: 1,
                block_height: 10,
                block_hash: [0xA4; 32],
                event_index: 0,
                recorded_at_unix_ms: FINALIZED_AT_MS + 210,
                entry: earlier_context.2,
            }],
            has_more: false,
            next_after: None,
        })
        .expect("finalize earlier retained validation");
    assert_eq!(
        producer
            .enqueue_validation(
                gateway_id,
                &earlier_replay_context,
                counted_validation(
                    FINALIZED_AT_MS + 230,
                    StreamTokenValidationStatusV1::Accepted,
                ),
            )
            .expect("completed non-head retry is retained"),
        ReputationJournalEnqueueOutcomeV1::ExactReplay {
            event_id: earlier_context.1
        }
    );
    let replay_context = (0_u8..16)
        .map(|index| counted_request_context(&format!("concurrent-nonce-{index:02}")))
        .find(|context| context.digest().ok() == Some(latest_context.0))
        .expect("recover latest exact request context");
    assert_eq!(
        producer
            .enqueue_validation(
                gateway_id,
                &replay_context,
                counted_validation(
                    FINALIZED_AT_MS + 250,
                    StreamTokenValidationStatusV1::Accepted,
                ),
            )
            .expect("latest retry is an exact replay"),
        ReputationJournalEnqueueOutcomeV1::ExactReplay {
            event_id: latest_context.1
        }
    );
    assert_eq!(outbox.status().expect("status").ready, 15);
    assert_eq!(outbox.status().expect("status").completed, 1);

    assert!(matches!(
        producer.enqueue_validation(
            gateway_id,
            &replay_context,
            counted_validation(
                FINALIZED_AT_MS + 251,
                StreamTokenValidationStatusV1::ProviderViolation(
                    iroha_data_model::sorafs::reputation::StreamTokenViolationKindV1::RequestQuotaExceeded,
                ),
            ),
        ),
        Err(ReputationRuntimeError::JournalSourceConflict)
    ));

    drop(producer);
    drop(outbox);
    let restored = Arc::new(
        ReputationJournalProducerOutboxV1::open(temp.path(), policy)
            .expect("restore producer checkpoint"),
    );
    stream_token_producer(Arc::clone(&restored))
        .enqueue_validation(
            gateway_id,
            &counted_request_context("restart-nonce-17"),
            counted_validation(
                FINALIZED_AT_MS + 300,
                StreamTokenValidationStatusV1::Accepted,
            ),
        )
        .expect("post-restart validation");
    let state = restored.state.lock().expect("restored producer state");
    assert_eq!(
        state
            .checkpoint
            .stream_token_gateway_heads
            .iter()
            .find(|head| head.binding.gateway_id == gateway_id)
            .expect("restored gateway head")
            .binding
            .gateway_sequence,
        17
    );
}

#[test]
fn counted_validation_saturation_does_not_advance_gateway_head() {
    let temp = TempDir::new().expect("tempdir");
    let mut policy = producer_policy();
    policy.max_pending = 1;
    let outbox = Arc::new(open_initialized_producer_outbox(temp.path(), policy));
    let producer = stream_token_producer(Arc::clone(&outbox));
    let gateway_id = [0x92; 32];
    producer
        .enqueue_validation(
            gateway_id,
            &counted_request_context("capacity-nonce-01"),
            counted_validation(
                FINALIZED_AT_MS - 100,
                StreamTokenValidationStatusV1::Accepted,
            ),
        )
        .expect("first validation");
    assert!(matches!(
        producer.enqueue_validation(
            gateway_id,
            &counted_request_context("capacity-nonce-02"),
            counted_validation(
                FINALIZED_AT_MS - 99,
                StreamTokenValidationStatusV1::Accepted,
            ),
        ),
        Err(ReputationRuntimeError::JournalResourceExhausted)
    ));
    let state = outbox.state.lock().expect("producer state");
    let head = state
        .checkpoint
        .stream_token_gateway_heads
        .iter()
        .find(|head| head.binding.gateway_id == gateway_id)
        .expect("gateway head");
    assert_eq!(head.binding.gateway_sequence, 1);
    assert_eq!(state.checkpoint.pending.len(), 1);
}

#[test]
fn bounded_gateway_replay_suffix_keeps_newest_rows_and_every_head() {
    let temp = TempDir::new().expect("tempdir");
    let mut policy = producer_policy();
    policy.max_completed = 2;
    let outbox = Arc::new(open_initialized_producer_outbox(temp.path(), policy));
    let producer = stream_token_producer(Arc::clone(&outbox));
    let first = counted_token(0x93, 1);
    let first_event_id = match producer
        .enqueue_authenticated_validation(provider(9), first)
        .expect("first gateway row")
    {
        StreamTokenReputationAdmissionOutcomeV1::Enqueued(
            ReputationJournalEnqueueOutcomeV1::Inserted { event_id },
        ) => event_id,
        other => panic!("unexpected first admission: {other:?}"),
    };
    for sequence in 2_u64..=3 {
        let mut outcome = counted_token(0x93, u8::try_from(sequence).expect("small sequence"));
        outcome.binding.gateway_sequence = sequence;
        producer
            .enqueue_authenticated_validation(provider(9), outcome)
            .expect("newer gateway row");
    }
    let state = outbox.state.lock().expect("producer state");
    assert_eq!(
        state
            .checkpoint
            .stream_token_gateway_admissions
            .iter()
            .map(|admission| admission.binding.gateway_sequence)
            .collect::<Vec<_>>(),
        vec![1, 2, 3],
        "the token replay cap must be independent of max_completed"
    );
    let mut candidate = state.checkpoint.clone();
    let admissions = std::mem::take(&mut candidate.stream_token_gateway_admissions);
    for admission in admissions {
        retain_stream_token_gateway_admission_suffix(&mut candidate, admission, 2)
            .expect("bounded replay retention");
    }
    assert_eq!(
        candidate
            .stream_token_gateway_admissions
            .iter()
            .map(|admission| admission.binding.gateway_sequence)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    let first_admission = state
        .checkpoint
        .stream_token_gateway_admissions
        .iter()
        .find(|admission| admission.event_id == first_event_id)
        .expect("first admission")
        .clone();
    retain_stream_token_gateway_admission_suffix(&mut candidate, first_admission, 2)
        .expect("an evicted old row cannot displace newer history");
    assert_eq!(
        candidate
            .stream_token_gateway_admissions
            .iter()
            .map(|admission| admission.binding.gateway_sequence)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    let head = candidate
        .stream_token_gateway_heads
        .iter()
        .find(|head| head.binding.gateway_id == first.binding.gateway_id)
        .expect("gateway head");
    assert_eq!(head.binding.gateway_sequence, 3);
    assert!(
        candidate
            .stream_token_gateway_admissions
            .iter()
            .any(|admission| admission.binding == head.binding
                && admission.event_id == head.event_id)
    );
    drop(state);
}

#[test]
fn bounded_gateway_replay_suffix_pins_every_head_across_gateways() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let producer = stream_token_producer(Arc::clone(&outbox));
    for gateway_marker in [0x95, 0x96] {
        let first = counted_token(gateway_marker, 1);
        producer
            .enqueue_authenticated_validation(provider(9), first)
            .expect("first gateway row");
        let mut second = counted_token(gateway_marker, 2);
        second.binding.gateway_sequence = 2;
        producer
            .enqueue_authenticated_validation(provider(9), second)
            .expect("second gateway row");
    }
    let state = outbox.state.lock().expect("producer state");
    let mut candidate = state.checkpoint.clone();
    let admissions = std::mem::take(&mut candidate.stream_token_gateway_admissions);
    for admission in admissions {
        retain_stream_token_gateway_admission_suffix(&mut candidate, admission, 3)
            .expect("bounded multi-gateway replay retention");
    }
    assert_eq!(candidate.stream_token_gateway_admissions.len(), 3);
    for head in &candidate.stream_token_gateway_heads {
        assert!(
            candidate
                .stream_token_gateway_admissions
                .iter()
                .any(|admission| admission.binding == head.binding
                    && admission.event_id == head.event_id),
            "each gateway head must remain pinned"
        );
    }
    assert_eq!(
        candidate
            .stream_token_gateway_admissions
            .iter()
            .map(|admission| (
                admission.binding.gateway_id,
                admission.binding.gateway_sequence,
            ))
            .collect::<Vec<_>>(),
        vec![([0x95; 32], 2), ([0x96; 32], 1), ([0x96; 32], 2)]
    );
}

#[test]
fn gateway_admission_checkpoint_rejects_canonical_and_head_cross_link_tampering() {
    let temp = TempDir::new().expect("tempdir");
    let policy = producer_policy();
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        policy.clone(),
    ));
    let producer = stream_token_producer(Arc::clone(&outbox));
    let first = counted_token(0x94, 1);
    let first_event_id = match producer
        .enqueue_authenticated_validation(provider(9), first)
        .expect("first admission")
    {
        StreamTokenReputationAdmissionOutcomeV1::Enqueued(
            ReputationJournalEnqueueOutcomeV1::Inserted { event_id },
        ) => event_id,
        other => panic!("unexpected first admission: {other:?}"),
    };
    let mut second = counted_token(0x94, 2);
    second.binding.gateway_sequence = 2;
    producer
        .enqueue_authenticated_validation(provider(9), second)
        .expect("second admission");
    let checkpoint = outbox
        .state
        .lock()
        .expect("producer state")
        .checkpoint
        .clone();

    let authority_policy = journal_authority_policy();
    let substituted_entry = ReputationJournalEntryV1::try_new(
        provider(8),
        authority_policy
            .canonical_digest()
            .expect("authority policy digest"),
        authority_policy.token_recorder_authority,
        first.validated_at_unix_ms,
        None,
        ReputationJournalPayloadV1::StreamTokenValidation(first),
    )
    .expect("canonical substituted admission entry");
    let mut canonical_tamper = checkpoint.clone();
    let substituted_admission = &mut canonical_tamper.stream_token_gateway_admissions[0];
    substituted_admission.admission_digest =
        stream_token_admission_digest(provider(8), &first).expect("substituted digest");
    substituted_admission.event_id = substituted_entry.event_id;
    substituted_admission.entry = substituted_entry;
    assert!(matches!(
        validate_journal_checkpoint_structure(&canonical_tamper, &policy, outbox.policy_digest,),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));

    let mut cross_link_tamper = checkpoint;
    cross_link_tamper.stream_token_gateway_heads[0].event_id = first_event_id;
    assert!(matches!(
        validate_journal_checkpoint_structure(
            &cross_link_tamper,
            &policy,
            outbox.policy_digest,
        ),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));
}

#[test]
fn producer_rejects_same_source_with_substituted_material() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let producer = stream_token_producer(outbox);
    producer
        .enqueue_authenticated_validation(provider(9), counted_token(4, 5))
        .expect("first token");
    assert!(matches!(
        producer.enqueue_authenticated_validation(provider(9), counted_token(4, 6)),
        Err(ReputationRuntimeError::JournalSourceConflict)
    ));
}

#[test]
fn stream_token_gateway_head_survives_restart_and_replays_only_exact_history() {
    let temp = TempDir::new().expect("tempdir");
    let policy = producer_policy();
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        policy.clone(),
    ));
    let producer = stream_token_producer(outbox.clone());
    let first = counted_token(4, 5);
    let first_event_id = match producer
        .enqueue_authenticated_validation(provider(9), first)
        .expect("first gateway sequence")
    {
        StreamTokenReputationAdmissionOutcomeV1::Enqueued(
            ReputationJournalEnqueueOutcomeV1::Inserted { event_id },
        ) => event_id,
        other => panic!("unexpected first admission: {other:?}"),
    };
    let mut second = counted_token(4, 6);
    second.binding.gateway_sequence = 2;
    let second_event_id = match producer
        .enqueue_authenticated_validation(provider(9), second)
        .expect("strictly newer gateway sequence")
    {
        StreamTokenReputationAdmissionOutcomeV1::Enqueued(
            ReputationJournalEnqueueOutcomeV1::Inserted { event_id },
        ) => event_id,
        other => panic!("unexpected second admission: {other:?}"),
    };
    let first_entry = outbox
        .state
        .lock()
        .expect("journal state")
        .checkpoint
        .pending
        .iter()
        .find(|delivery| delivery.entry.event_id == first_event_id)
        .expect("first pending entry")
        .entry
        .clone();
    assert_eq!(
        outbox
            .reconcile_finalized_journal_page(ReputationJournalFinalizedEventPageV1 {
                finalized_cursor: ReputationJournalFinalizedCursorV1 {
                    height: 10,
                    block_hash: [0xA5; 32],
                    finalized_at_unix_ms: FINALIZED_AT_MS.saturating_add(100),
                },
                events: vec![ReputationJournalFinalizedEventV1 {
                    sequence: 1,
                    block_height: 10,
                    block_hash: [0xA5; 32],
                    event_index: 0,
                    recorded_at_unix_ms: FINALIZED_AT_MS.saturating_add(50),
                    entry: first_entry,
                }],
                has_more: false,
                next_after: None,
            })
            .expect("older pending sequence may finalize after a newer admission"),
        1
    );
    assert_eq!(outbox.status().expect("status").ready, 1);
    assert_eq!(outbox.status().expect("status").completed, 1);
    drop(producer);
    drop(outbox);

    let restored = Arc::new(
        ReputationJournalProducerOutboxV1::open(temp.path(), policy.clone())
            .expect("restore producer outbox"),
    );
    let producer = stream_token_producer(restored.clone());
    assert_eq!(
        producer
            .enqueue_authenticated_validation(provider(9), second)
            .expect("latest exact replay"),
        StreamTokenReputationAdmissionOutcomeV1::Enqueued(
            ReputationJournalEnqueueOutcomeV1::ExactReplay {
                event_id: second_event_id
            }
        )
    );

    let mut substituted_context = second;
    substituted_context.binding.request_context_digest[0] ^= 1;
    assert!(matches!(
        producer.enqueue_authenticated_validation(provider(9), substituted_context),
        Err(ReputationRuntimeError::JournalSourceConflict)
    ));
    let mut substituted_outcome = second;
    substituted_outcome.status = StreamTokenValidationStatusV1::ProviderViolation(
        iroha_data_model::sorafs::reputation::StreamTokenViolationKindV1::RequestQuotaExceeded,
    );
    assert!(matches!(
        producer.enqueue_authenticated_validation(provider(9), substituted_outcome),
        Err(ReputationRuntimeError::JournalSourceConflict)
    ));
    assert!(matches!(
        producer.enqueue_authenticated_validation(provider(8), second),
        Err(ReputationRuntimeError::JournalSourceConflict)
    ));
    assert_eq!(
        producer
            .enqueue_authenticated_validation(provider(9), first)
            .expect("retained older exact replay"),
        StreamTokenReputationAdmissionOutcomeV1::Enqueued(
            ReputationJournalEnqueueOutcomeV1::ExactReplay {
                event_id: first_event_id
            }
        )
    );
    let mut stale_substituted = first;
    stale_substituted.status = StreamTokenValidationStatusV1::ProviderViolation(
        iroha_data_model::sorafs::reputation::StreamTokenViolationKindV1::RequestQuotaExceeded,
    );
    assert!(matches!(
        producer.enqueue_authenticated_validation(provider(9), stale_substituted),
        Err(ReputationRuntimeError::JournalSourceConflict)
    ));

    let mut third = second;
    third.binding.gateway_sequence = 3;
    third.binding.request_context_digest = [0x77; 32];
    third.validated_at_unix_ms = FINALIZED_AT_MS.saturating_add(260);
    let third_pre_rotation_event_id = match producer
        .enqueue_authenticated_validation(provider(9), third)
        .expect("strictly increasing gateway sequence")
    {
        StreamTokenReputationAdmissionOutcomeV1::Enqueued(
            ReputationJournalEnqueueOutcomeV1::Inserted { event_id },
        ) => event_id,
        other => panic!("unexpected third admission: {other:?}"),
    };

    let current_policy = policy.authority_policy.clone();
    restored
        .synchronize_authority_policy(
            authority_record(current_policy.clone(), FINALIZED_AT_MS - 1_000),
            ReputationJournalFinalizedCursorV1 {
                height: 11,
                block_hash: [0xA6; 32],
                finalized_at_unix_ms: FINALIZED_AT_MS.saturating_add(200),
            },
        )
        .expect("initialize active policy record");
    let mut successor = current_policy.clone();
    successor.revision = successor.revision.saturating_add(1);
    successor.predecessor_policy_digest =
        Some(current_policy.canonical_digest().expect("current digest"));
    successor.token_recorder_authority = account(0x71);
    let successor_authority = successor.token_recorder_authority.clone();
    assert_eq!(
        restored
            .synchronize_authority_policy(
                authority_record(successor, FINALIZED_AT_MS.saturating_add(250)),
                ReputationJournalFinalizedCursorV1 {
                    height: 12,
                    block_hash: [0xA7; 32],
                    finalized_at_unix_ms: FINALIZED_AT_MS.saturating_add(300),
                },
            )
            .expect("rotate multiple ready sequences behind one gateway head"),
        ReputationJournalPolicySyncOutcomeV1::Rotated { rebound_ready: 1 }
    );
    let state = restored.state.lock().expect("rotated producer state");
    let rebound = state
        .checkpoint
        .pending
        .iter()
        .find(|delivery| {
            matches!(
                &delivery.entry.payload,
                ReputationJournalPayloadV1::StreamTokenValidation(outcome)
                    if outcome.binding == third.binding
            )
        })
        .expect("rebound stream-token row");
    assert_ne!(rebound.entry.event_id, third_pre_rotation_event_id);
    assert_eq!(rebound.entry.recorded_by, successor_authority);
    let head = state
        .checkpoint
        .stream_token_gateway_heads
        .iter()
        .find(|head| head.binding == third.binding)
        .expect("rebound gateway head");
    assert_eq!(head.event_id, rebound.entry.event_id);
    let admission = state
        .checkpoint
        .stream_token_gateway_admissions
        .iter()
        .find(|admission| admission.binding == third.binding)
        .expect("rebound gateway admission");
    assert_eq!(admission.event_id, rebound.entry.event_id);
    assert_eq!(admission.entry, rebound.entry);
}

#[test]
fn ambiguous_journal_append_survives_restart_and_requires_later_finality() {
    let temp = TempDir::new().expect("tempdir");
    let policy = producer_policy();
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        policy.clone(),
    ));
    let producer = por_producer(outbox.clone());
    let mut terminal = verified_por(8);
    terminal.decided_at_unix_ms = FINALIZED_AT_MS - 250;
    let source_time_unix_ms = terminal.decided_at_unix_ms;
    let event_id = match producer
        .enqueue_terminal(provider(7), terminal)
        .expect("enqueue PoR")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    let submitted_instruction = outbox
        .begin_submission(
            event_id,
            ReputationFinalizedIdentityV1 {
                height: 10,
                block_hash: [0x91; 32],
            },
        )
        .expect("begin submission");
    let ReputationJournalAppendInstructionV1::Por(instruction) =
        &submitted_instruction.instruction
    else {
        panic!("PoR producer must emit only the native PoR append");
    };
    assert_eq!(instruction.entry().source_time_unix_ms, source_time_unix_ms);
    let ReputationJournalPayloadV1::PorTerminal(outcome) = &instruction.entry().payload else {
        panic!("PoR append must retain the typed terminal");
    };
    assert_eq!(outcome.decided_at_unix_ms, source_time_unix_ms);
    outbox.mark_submitted(event_id).expect("submitted");
    drop(producer);
    drop(outbox);

    let restored =
        ReputationJournalProducerOutboxV1::open(temp.path(), policy).expect("restore outbox");
    let restored_submission = {
        let state = restored.state.lock().expect("restored journal state");
        state
            .checkpoint
            .pending
            .iter()
            .find(|delivery| delivery.entry.event_id == event_id)
            .expect("restored submitted delivery")
            .submission(&restored.policy.chain_id)
            .expect("restore exact submitted instruction")
    };
    assert_eq!(
        restored_submission.instruction,
        submitted_instruction.instruction
    );
    assert_eq!(
        restored.pending(1).expect("pending")[0].state,
        ReputationJournalDeliveryStateV1::Submitted
    );
    assert!(matches!(
        restored.mark_finalized_absent(
            event_id,
            ReputationFinalizedIdentityV1 {
                height: 10,
                block_hash: [0x91; 32],
            },
            [0x92; 32],
        ),
        Err(ReputationRuntimeError::FinalizedAbsenceNotProven)
    ));
    assert!(matches!(
        restored.mark_finalized_absent(
            event_id,
            ReputationFinalizedIdentityV1 {
                height: 11,
                block_hash: [0x93; 32],
            },
            [0x94; 32],
        ),
        Err(ReputationRuntimeError::FinalizedAbsenceNotProven)
    ));
    reconcile_empty_journal(
        &restored,
        11,
        [0x93; 32],
        FINALIZED_AT_MS.saturating_add(1_000),
    );
    assert!(matches!(
        restored
            .mark_finalized_absent(
                event_id,
                ReputationFinalizedIdentityV1 {
                    height: 11,
                    block_hash: [0x93; 32],
                },
                [0x94; 32],
            )
            .expect("later absence"),
        ReputationJournalDeliveryOutcomeV1::RetryReady { attempts: 1 }
    ));
}

#[test]
fn committed_journal_ack_is_exactly_once_and_fork_safe() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let producer = por_producer(outbox.clone());
    let event_id = match producer
        .enqueue_terminal(provider(7), verified_por(9))
        .expect("enqueue PoR")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    outbox
        .begin_submission(
            event_id,
            ReputationFinalizedIdentityV1 {
                height: 10,
                block_hash: [0xA1; 32],
            },
        )
        .expect("begin");
    let committed = ReputationCommittedEventIdentityV1 {
        sequence: 5,
        block_height: 11,
        block_hash: [0xA2; 32],
        event_index: 2,
    };
    assert_eq!(
        outbox
            .acknowledge_committed(event_id, committed)
            .expect("commit"),
        ReputationJournalDeliveryOutcomeV1::Committed
    );
    assert_eq!(
        outbox
            .acknowledge_committed(event_id, committed)
            .expect("replay"),
        ReputationJournalDeliveryOutcomeV1::ExactReplay
    );
    let forked = ReputationCommittedEventIdentityV1 {
        block_hash: [0xA3; 32],
        ..committed
    };
    assert!(matches!(
        outbox.acknowledge_committed(event_id, forked),
        Err(ReputationRuntimeError::JournalAcknowledgementConflict)
    ));
}

#[test]
fn scanner_tombstones_peer_commit_before_local_callback_and_restart() {
    let temp = TempDir::new().expect("tempdir");
    let policy = producer_policy();
    let outbox = open_initialized_producer_outbox(temp.path(), policy.clone());
    let terminal = verified_por(0x2A);
    let entry = ReputationJournalEntryV1::try_new(
        provider(7),
        policy.authority_policy_digest,
        policy.authority_policy.por_recorder_authority.clone(),
        terminal.decided_at_unix_ms,
        None,
        ReputationJournalPayloadV1::PorTerminal(terminal.clone()),
    )
    .expect("peer entry");
    let event_id = entry.event_id;
    assert_eq!(
        outbox
            .reconcile_finalized_journal_page(ReputationJournalFinalizedEventPageV1 {
                finalized_cursor: ReputationJournalFinalizedCursorV1 {
                    height: 10,
                    block_hash: [0xAA; 32],
                    finalized_at_unix_ms: FINALIZED_AT_MS.saturating_add(100),
                },
                events: vec![ReputationJournalFinalizedEventV1 {
                    sequence: 1,
                    block_height: 10,
                    block_hash: [0xAA; 32],
                    event_index: 0,
                    recorded_at_unix_ms: FINALIZED_AT_MS.saturating_add(50),
                    entry,
                }],
                has_more: false,
                next_after: None,
            })
            .expect("scan peer commit"),
        0
    );
    assert_eq!(outbox.status().expect("status").completed, 1);
    drop(outbox);

    let restored = Arc::new(
        ReputationJournalProducerOutboxV1::open(temp.path(), policy).expect("restore"),
    );
    assert_eq!(
        por_producer(Arc::clone(&restored))
            .enqueue_terminal(provider(7), terminal)
            .expect("late callback"),
        ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id }
    );
    assert_eq!(restored.status().expect("status").ready, 0);
}

#[test]
fn delivery_worker_treats_queue_receipt_as_non_final_until_exact_event_is_scanned() {
    let temp = TempDir::new().expect("tempdir");
    let policy = journal_authority_policy();
    let record = authority_record(policy.clone(), FINALIZED_AT_MS - 1_000);
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        ReputationJournalProducerPolicyV1::strict_v1(
            ChainId::from("reputation-runtime-test"),
            policy,
        )
        .expect("producer policy"),
    ));
    let event_id = match por_producer(Arc::clone(&outbox))
        .enqueue_terminal(provider(7), verified_por(0x31))
        .expect("enqueue terminal")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    let query_qualification = ReputationRuntimeProviderQualificationV1::new(
        REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1,
        [0xC1; 32],
    );
    let query = Arc::new(ScriptedDeliveryQuery {
        handle: "ledger.finalized.primary".to_owned(),
        qualification: query_qualification,
        views: Mutex::new(VecDeque::from([delivery_view(
            10,
            [0xB1; 32],
            FINALIZED_AT_MS + 100,
            record.clone(),
            Vec::new(),
        )])),
    });
    let submitter = Arc::new(RecordingJournalSubmitter {
        handle: "queue.reputation.journal".to_owned(),
        qualification: ReputationRuntimeProviderQualificationV1::new(
            REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1,
            reputation_journal_submitter_policy_digest_v1(
                &ChainId::from("reputation-runtime-test"),
                "queue.reputation.journal",
            )
            .expect("submitter policy digest"),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let worker = ReputationJournalDeliveryWorkerV1::new(
        Arc::clone(&outbox),
        ReputationJournalDeliveryPolicyV1::strict_v1(
            ChainId::from("reputation-runtime-test"),
            query.handle.clone(),
            query_qualification,
            submitter.handle.clone(),
        )
        .expect("delivery policy"),
        query.clone(),
        submitter.clone(),
    )
    .expect("worker");
    let first = worker.reconcile_once().expect("queue tick");
    assert_eq!(first.queued, 1);
    assert_eq!(first.committed, 0);
    assert_eq!(outbox.status().expect("status").submitted, 1);
    assert!(
        !worker.status().expect("worker status").ready,
        "a queue receipt must not fabricate finality"
    );

    let request = submitter.requests.lock().expect("request lock")[0].clone();
    assert_eq!(request.event_id, event_id);
    request.validate().expect("exact request validates");
    let mut tampered_request = request.clone();
    tampered_request.attempt = tampered_request.attempt.saturating_add(1);
    assert!(matches!(
        tampered_request.validate(),
        Err(ReputationRuntimeError::InvalidJournalTransition)
    ));
    let entry = match request.instruction {
        ReputationJournalAppendInstructionV1::Por(instruction) => instruction.entry().clone(),
        ReputationJournalAppendInstructionV1::StreamToken(_) => {
            panic!("PoR callback must create the PoR append")
        }
    };
    query
        .views
        .lock()
        .expect("script lock")
        .push_back(delivery_view(
            11,
            [0xB2; 32],
            FINALIZED_AT_MS + 200,
            record,
            vec![ReputationJournalFinalizedEventV1 {
                sequence: 1,
                block_height: 11,
                block_hash: [0xB2; 32],
                event_index: 0,
                recorded_at_unix_ms: FINALIZED_AT_MS + 150,
                entry,
            }],
        ));
    let second = worker.reconcile_once().expect("commit tick");
    assert_eq!(second.committed, 1);
    assert_eq!(outbox.status().expect("status").submitted, 0);
    assert!(worker.status().expect("worker status").ready);
}

#[test]
fn policy_history_recovery_applies_one_and_multiple_missed_rotations_before_open() {
    let first_policy = journal_authority_policy();
    let second_policy = successor_authority_policy(&first_policy, 0x51);
    let third_policy = successor_authority_policy(&second_policy, 0x52);
    let first_record = authority_record(first_policy.clone(), FINALIZED_AT_MS - 1_000);
    let second_record = authority_record(second_policy.clone(), FINALIZED_AT_MS + 100);
    let third_record = authority_record(third_policy.clone(), FINALIZED_AT_MS + 200);
    let finalized = ReputationJournalFinalizedCursorV1 {
        height: 12,
        block_hash: [0xC8; 32],
        finalized_at_unix_ms: FINALIZED_AT_MS + 300,
    };

    let strict_missed = TempDir::new().expect("strict-missed tempdir");
    assert!(matches!(
        ReputationJournalProducerOutboxV1::open(
            strict_missed.path(),
            ReputationJournalProducerPolicyV1::strict_v1(
                ChainId::from("reputation-runtime-test"),
                second_policy.clone(),
            )
            .expect("second policy"),
        ),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));

    let one_missed = TempDir::new().expect("one-missed tempdir");
    let initial = ReputationJournalProducerOutboxV1::open(
        one_missed.path(),
        ReputationJournalProducerPolicyV1::strict_v1(
            ChainId::from("reputation-runtime-test"),
            first_policy.clone(),
        )
        .expect("initial policy"),
    )
    .expect("initial outbox");
    initial
        .synchronize_authority_policy(first_record.clone(), finalized)
        .expect("initialize first policy");
    drop(initial);

    let recovered = ReputationJournalProducerOutboxV1::open_with_authority_policy_history(
        one_missed.path(),
        ReputationJournalProducerPolicyV1::strict_v1(
            ChainId::from("reputation-runtime-test"),
            second_policy.clone(),
        )
        .expect("second policy"),
        &[first_record.clone(), second_record.clone()],
        finalized,
    )
    .expect("recover one missed rotation");
    assert_eq!(
        recovered
            .scan_status()
            .expect("one-missed recovery status")
            .active_authority_policy_revision,
        2
    );
    drop(recovered);
    ReputationJournalProducerOutboxV1::open(
        one_missed.path(),
        ReputationJournalProducerPolicyV1::strict_v1(
            ChainId::from("reputation-runtime-test"),
            second_policy,
        )
        .expect("strict second policy"),
    )
    .expect("ordinary strict open accepts the recovered terminal policy");

    let multiple_missed = TempDir::new().expect("multiple-missed tempdir");
    let initial = ReputationJournalProducerOutboxV1::open(
        multiple_missed.path(),
        ReputationJournalProducerPolicyV1::strict_v1(
            ChainId::from("reputation-runtime-test"),
            first_policy,
        )
        .expect("initial policy"),
    )
    .expect("initial outbox");
    initial
        .synchronize_authority_policy(first_record.clone(), finalized)
        .expect("initialize first policy");
    drop(initial);

    let recovered = ReputationJournalProducerOutboxV1::open_with_authority_policy_history(
        multiple_missed.path(),
        ReputationJournalProducerPolicyV1::strict_v1(
            ChainId::from("reputation-runtime-test"),
            third_policy.clone(),
        )
        .expect("third policy"),
        &[
            first_record.clone(),
            second_record.clone(),
            third_record.clone(),
        ],
        finalized,
    )
    .expect("recover multiple missed rotations");
    let state = recovered.state.lock().expect("recovered state");
    assert_eq!(state.checkpoint.authority_policy_records.len(), 3);
    assert_eq!(
        state.checkpoint.active_authority_policy_record,
        Some(third_record)
    );
    drop(state);
    drop(recovered);
    ReputationJournalProducerOutboxV1::open(
        multiple_missed.path(),
        ReputationJournalProducerPolicyV1::strict_v1(
            ChainId::from("reputation-runtime-test"),
            third_policy,
        )
        .expect("strict third policy"),
    )
    .expect("recovered multi-rotation checkpoint survives strict restart");
}

#[test]
fn policy_history_recovery_rejects_skips_duplicates_and_substitution() {
    let first_policy = journal_authority_policy();
    let second_policy = successor_authority_policy(&first_policy, 0x61);
    let third_policy = successor_authority_policy(&second_policy, 0x62);
    let first_record = authority_record(first_policy.clone(), FINALIZED_AT_MS - 1_000);
    let second_record = authority_record(second_policy.clone(), FINALIZED_AT_MS + 100);
    let third_record = authority_record(third_policy.clone(), FINALIZED_AT_MS + 200);
    let finalized = ReputationJournalFinalizedCursorV1 {
        height: 12,
        block_hash: [0xC9; 32],
        finalized_at_unix_ms: FINALIZED_AT_MS + 300,
    };
    let temp = TempDir::new().expect("tempdir");
    let initial = ReputationJournalProducerOutboxV1::open(
        temp.path(),
        ReputationJournalProducerPolicyV1::strict_v1(
            ChainId::from("reputation-runtime-test"),
            first_policy,
        )
        .expect("first policy"),
    )
    .expect("initial outbox");
    initial
        .synchronize_authority_policy(first_record.clone(), finalized)
        .expect("initialize first record");
    drop(initial);

    assert!(matches!(
        ReputationJournalProducerOutboxV1::open_with_authority_policy_history(
            temp.path(),
            ReputationJournalProducerPolicyV1::strict_v1(
                ChainId::from("reputation-runtime-test"),
                third_policy,
            )
            .expect("third policy"),
            &[first_record.clone(), third_record],
            finalized,
        ),
        Err(ReputationRuntimeError::AuthorityPolicyLineage)
    ));
    assert!(matches!(
        ReputationJournalProducerOutboxV1::open_with_authority_policy_history(
            temp.path(),
            ReputationJournalProducerPolicyV1::strict_v1(
                ChainId::from("reputation-runtime-test"),
                second_policy.clone(),
            )
            .expect("second policy"),
            &[
                first_record.clone(),
                second_record.clone(),
                second_record.clone(),
            ],
            finalized,
        ),
        Err(ReputationRuntimeError::AuthorityPolicyLineage)
    ));

    let recovered = ReputationJournalProducerOutboxV1::open_with_authority_policy_history(
        temp.path(),
        ReputationJournalProducerPolicyV1::strict_v1(
            ChainId::from("reputation-runtime-test"),
            second_policy.clone(),
        )
        .expect("second policy"),
        &[first_record.clone(), second_record.clone()],
        finalized,
    )
    .expect("establish retained second record");
    drop(recovered);
    let substituted_record = ReputationJournalAuthorityPolicyRecordV1::try_new(
        second_policy.clone(),
        account(0x7F),
        second_record.activated_at_unix_ms,
    )
    .expect("substituted activation metadata remains structurally valid");
    assert!(matches!(
        ReputationJournalProducerOutboxV1::open_with_authority_policy_history(
            temp.path(),
            ReputationJournalProducerPolicyV1::strict_v1(
                ChainId::from("reputation-runtime-test"),
                second_policy,
            )
            .expect("second policy"),
            &[first_record, substituted_record],
            finalized,
        ),
        Err(ReputationRuntimeError::AuthorityPolicyLineage)
    ));
}

#[test]
fn policy_rotation_rebinds_only_ready_rows_and_preserves_ambiguous_bytes() {
    let temp = TempDir::new().expect("tempdir");
    let first_policy = journal_authority_policy();
    let first_activation = FINALIZED_AT_MS - 1_000;
    let outbox = Arc::new(
        ReputationJournalProducerOutboxV1::open(
            temp.path(),
            ReputationJournalProducerPolicyV1::strict_v1(
                ChainId::from("reputation-runtime-test"),
                first_policy.clone(),
            )
            .expect("producer policy"),
        )
        .expect("outbox"),
    );
    let first_cursor = ReputationJournalFinalizedCursorV1 {
        height: 10,
        block_hash: [0xC1; 32],
        finalized_at_unix_ms: FINALIZED_AT_MS + 100,
    };
    outbox
        .synchronize_authority_policy(
            authority_record(first_policy.clone(), first_activation),
            first_cursor,
        )
        .expect("initialize policy");
    let producer = por_producer(Arc::clone(&outbox));
    let first_id = match producer
        .enqueue_terminal(provider(7), verified_por(0x41))
        .expect("first")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    let second_id = match producer
        .enqueue_terminal(provider(8), verified_por(0x42))
        .expect("second")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    let mut post_activation = verified_por(0x43);
    post_activation.issued_at_unix_ms = post_activation.issued_at_unix_ms.saturating_add(200);
    post_activation.deadline_at_unix_ms =
        post_activation.deadline_at_unix_ms.saturating_add(200);
    post_activation.responded_at_unix_ms = post_activation
        .responded_at_unix_ms
        .map(|responded_at| responded_at.saturating_add(200));
    post_activation.decided_at_unix_ms = post_activation.decided_at_unix_ms.saturating_add(200);
    let post_activation_id = match producer
        .enqueue_terminal(provider(9), post_activation)
        .expect("post-activation source queued before observing rotation")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    let ambiguous = outbox
        .begin_submission(
            first_id,
            ReputationFinalizedIdentityV1 {
                height: 10,
                block_hash: [0xC1; 32],
            },
        )
        .expect("capture first bytes");

    let mut successor = first_policy.clone();
    successor.revision = 2;
    successor.predecessor_policy_digest =
        Some(first_policy.canonical_digest().expect("first digest"));
    successor.por_recorder_authority = account(0x51);
    let successor_activation = FINALIZED_AT_MS + 150;
    let successor_record = authority_record(successor.clone(), successor_activation);
    assert_eq!(
        outbox
            .synchronize_authority_policy(
                successor_record.clone(),
                ReputationJournalFinalizedCursorV1 {
                    height: 11,
                    block_hash: [0xC2; 32],
                    finalized_at_unix_ms: FINALIZED_AT_MS + 200,
                },
            )
            .expect("rotate"),
        ReputationJournalPolicySyncOutcomeV1::Rotated { rebound_ready: 1 }
    );

    let late_historical_id = match producer
        .enqueue_terminal(provider(11), verified_por(0x45))
        .expect("first-seen historical source after rotation")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    let mut boundary_source = verified_por(0x46);
    boundary_source.issued_at_unix_ms = boundary_source
        .issued_at_unix_ms
        .saturating_add(successor_activation - FINALIZED_AT_MS);
    boundary_source.deadline_at_unix_ms = boundary_source
        .deadline_at_unix_ms
        .saturating_add(successor_activation - FINALIZED_AT_MS);
    boundary_source.responded_at_unix_ms = boundary_source
        .responded_at_unix_ms
        .map(|timestamp| timestamp.saturating_add(successor_activation - FINALIZED_AT_MS));
    boundary_source.decided_at_unix_ms = successor_activation;
    let boundary_id = match producer
        .enqueue_terminal(provider(12), boundary_source)
        .expect("successor activation boundary")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    let (late_policy_digest, late_authority, boundary_policy_digest, boundary_authority) = {
        let state = outbox.state.lock().expect("outbox state");
        let late = state
            .checkpoint
            .pending
            .iter()
            .find(|delivery| delivery.entry.event_id == late_historical_id)
            .expect("late historical row");
        let boundary = state
            .checkpoint
            .pending
            .iter()
            .find(|delivery| delivery.entry.event_id == boundary_id)
            .expect("boundary row");
        (
            late.entry.authority_policy_digest,
            late.entry.recorded_by.clone(),
            boundary.entry.authority_policy_digest,
            boundary.entry.recorded_by.clone(),
        )
    };
    assert_eq!(
        late_policy_digest,
        first_policy.canonical_digest().expect("first digest")
    );
    assert_eq!(late_authority, first_policy.por_recorder_authority);
    assert_eq!(boundary_policy_digest, successor_record.policy_digest);
    assert_eq!(boundary_authority, successor.por_recorder_authority);

    let mut predating_source = verified_por(0x47);
    let predating_delta = FINALIZED_AT_MS - first_activation + 1;
    predating_source.issued_at_unix_ms = predating_source
        .issued_at_unix_ms
        .saturating_sub(predating_delta);
    predating_source.deadline_at_unix_ms = predating_source
        .deadline_at_unix_ms
        .saturating_sub(predating_delta);
    predating_source.responded_at_unix_ms = predating_source
        .responded_at_unix_ms
        .map(|timestamp| timestamp.saturating_sub(predating_delta));
    predating_source.decided_at_unix_ms = predating_source
        .decided_at_unix_ms
        .saturating_sub(predating_delta);
    assert!(matches!(
        producer.enqueue_terminal(provider(13), predating_source),
        Err(ReputationRuntimeError::InvalidAuthorityPolicy)
    ));

    let pending = outbox.pending(8).expect("pending");
    assert!(
        pending.iter().any(|row| {
            row.event_id == ambiguous.event_id
                && row.state == ReputationJournalDeliveryStateV1::Ambiguous
        }),
        "ambiguous exact bytes must remain immutable across rotation"
    );
    assert!(
        pending.iter().any(|row| row.event_id == second_id),
        "source material from before activation must retain its historical policy"
    );
    assert!(
        pending.iter().all(|row| row.event_id != post_activation_id),
        "a never-exposed Ready row sourced after activation must be rebound"
    );
    assert_eq!(
        producer
            .enqueue_terminal(provider(7), verified_por(0x41))
            .expect("retained source replay resolves before current-policy construction"),
        ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id: first_id }
    );
    let mut substituted_source = verified_por(0x41);
    substituted_source.decided_at_unix_ms =
        substituted_source.decided_at_unix_ms.saturating_add(1);
    assert!(matches!(
        producer.enqueue_terminal(provider(7), substituted_source),
        Err(ReputationRuntimeError::JournalSourceConflict)
    ));

    reconcile_empty_journal(&outbox, 12, [0xC3; 32], FINALIZED_AT_MS.saturating_add(300));
    outbox
        .mark_finalized_absent(
            first_id,
            ReputationFinalizedIdentityV1 {
                height: 12,
                block_hash: [0xC3; 32],
            },
            [0xC4; 32],
        )
        .expect("prove old append absent");
    let rebound = outbox
        .begin_submission_against_active_policy(
            first_id,
            successor_record.policy_digest,
            ReputationFinalizedIdentityV1 {
                height: 12,
                block_hash: [0xC3; 32],
            },
            FINALIZED_AT_MS.saturating_add(300),
        )
        .expect("retry source-time-valid historical bytes");
    assert_eq!(rebound.event_id, first_id);
    assert_eq!(rebound.authority, first_policy.por_recorder_authority);

    let mut not_yet_finalized_source = verified_por(0x44);
    not_yet_finalized_source.issued_at_unix_ms = not_yet_finalized_source
        .issued_at_unix_ms
        .saturating_add(400);
    not_yet_finalized_source.deadline_at_unix_ms = not_yet_finalized_source
        .deadline_at_unix_ms
        .saturating_add(400);
    not_yet_finalized_source.responded_at_unix_ms = not_yet_finalized_source
        .responded_at_unix_ms
        .map(|responded_at| responded_at.saturating_add(400));
    not_yet_finalized_source.decided_at_unix_ms = not_yet_finalized_source
        .decided_at_unix_ms
        .saturating_add(400);
    let future_event_id = match producer
        .enqueue_terminal(provider(10), not_yet_finalized_source)
        .expect("retain source awaiting a sufficiently new finalized view")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    assert!(matches!(
        outbox.begin_submission_against_active_policy(
            future_event_id,
            successor_record.policy_digest,
            ReputationFinalizedIdentityV1 {
                height: 12,
                block_hash: [0xC3; 32],
            },
            FINALIZED_AT_MS.saturating_add(300),
        ),
        Err(ReputationRuntimeError::JournalSourceNotFinalized)
    ));

    drop(producer);
    drop(outbox);
    assert!(matches!(
        ReputationJournalProducerOutboxV1::open(
            temp.path(),
            ReputationJournalProducerPolicyV1::strict_v1(
                ChainId::from("reputation-runtime-test"),
                first_policy.clone(),
            )
            .expect("stale producer policy"),
        ),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));
    let mut substituted_successor = successor.clone();
    substituted_successor.por_recorder_authority = account(0x52);
    assert!(matches!(
        ReputationJournalProducerOutboxV1::open(
            temp.path(),
            ReputationJournalProducerPolicyV1::strict_v1(
                ChainId::from("reputation-runtime-test"),
                substituted_successor,
            )
            .expect("substituted producer policy"),
        ),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));
    let mut skipped_successor = successor.clone();
    skipped_successor.revision = skipped_successor.revision.saturating_add(1);
    skipped_successor.predecessor_policy_digest =
        Some(successor.canonical_digest().expect("successor digest"));
    assert!(matches!(
        ReputationJournalProducerOutboxV1::open(
            temp.path(),
            ReputationJournalProducerPolicyV1::strict_v1(
                ChainId::from("reputation-runtime-test"),
                skipped_successor,
            )
            .expect("skipped producer policy"),
        ),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));
    let restored = Arc::new(
        ReputationJournalProducerOutboxV1::open(
            temp.path(),
            ReputationJournalProducerPolicyV1::strict_v1(
                ChainId::from("reputation-runtime-test"),
                successor,
            )
            .expect("producer policy"),
        )
        .expect("restore rotated producer checkpoint"),
    );
    let restored_producer = por_producer(restored);
    assert_eq!(
        restored_producer
            .enqueue_terminal(provider(7), verified_por(0x41))
            .expect("exact retained replay after restart"),
        ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id: first_id }
    );
}

#[test]
fn durable_journal_scan_rejects_same_height_fork() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = ReputationJournalProducerOutboxV1::open(temp.path(), producer_policy())
        .expect("outbox");
    let first = ReputationJournalFinalizedEventPageV1 {
        finalized_cursor: ReputationJournalFinalizedCursorV1 {
            height: 10,
            block_hash: [0xD1; 32],
            finalized_at_unix_ms: FINALIZED_AT_MS,
        },
        events: Vec::new(),
        has_more: false,
        next_after: None,
    };
    outbox
        .reconcile_finalized_journal_page(first)
        .expect("first scan");
    let fork = ReputationJournalFinalizedEventPageV1 {
        finalized_cursor: ReputationJournalFinalizedCursorV1 {
            height: 10,
            block_hash: [0xD2; 32],
            finalized_at_unix_ms: FINALIZED_AT_MS,
        },
        events: Vec::new(),
        has_more: false,
        next_after: None,
    };
    assert!(matches!(
        outbox.reconcile_finalized_journal_page(fork),
        Err(ReputationRuntimeError::FinalizedFork)
    ));
}

#[test]
fn completed_suffix_compacts_without_reordering_checkpoint_sequence() {
    let temp = TempDir::new().expect("tempdir");
    let mut policy = producer_policy();
    policy.max_completed = 1;
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        policy.clone(),
    ));
    let producer = por_producer(outbox.clone());
    let first = match producer
        .enqueue_terminal(provider(7), verified_por(0x21))
        .expect("first PoR")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    let second = match producer
        .enqueue_terminal(provider(7), verified_por(0x22))
        .expect("second PoR")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    let baseline = ReputationFinalizedIdentityV1 {
        height: 10,
        block_hash: [0xA4; 32],
    };
    outbox
        .begin_submission(first, baseline)
        .expect("begin first");
    outbox
        .begin_submission(second, baseline)
        .expect("begin second");
    outbox
        .acknowledge_committed(
            second,
            ReputationCommittedEventIdentityV1 {
                sequence: 2,
                block_height: 11,
                block_hash: [0xA5; 32],
                event_index: 1,
            },
        )
        .expect("commit second");
    outbox
        .acknowledge_committed(
            first,
            ReputationCommittedEventIdentityV1 {
                sequence: 1,
                block_height: 11,
                block_hash: [0xA5; 32],
                event_index: 0,
            },
        )
        .expect("commit first");
    assert_eq!(outbox.status().expect("status").completed, 1);
    drop(producer);
    drop(outbox);
    assert_eq!(
        ReputationJournalProducerOutboxV1::open(temp.path(), policy)
            .expect("restore compacted outbox")
            .status()
            .expect("restored status")
            .next_sequence,
        3
    );
}

#[test]
fn direct_acknowledgement_rejects_committed_lineage_conflicts_before_compaction() {
    let first_committed = ReputationCommittedEventIdentityV1 {
        sequence: 1,
        block_height: 10,
        block_hash: [0xA6; 32],
        event_index: 0,
    };
    for (label, marker, conflicting) in [
        (
            "duplicate sequence",
            0x71,
            ReputationCommittedEventIdentityV1 {
                sequence: 1,
                block_height: 10,
                block_hash: [0xA6; 32],
                event_index: 1,
            },
        ),
        (
            "reordered block height",
            0x72,
            ReputationCommittedEventIdentityV1 {
                sequence: 2,
                block_height: 9,
                block_hash: [0xA5; 32],
                event_index: 0,
            },
        ),
        (
            "same-height block fork",
            0x73,
            ReputationCommittedEventIdentityV1 {
                sequence: 2,
                block_height: 10,
                block_hash: [0xA7; 32],
                event_index: 1,
            },
        ),
    ] {
        let temp = TempDir::new().expect("tempdir");
        let mut policy = producer_policy();
        policy.max_completed = 1;
        let outbox = Arc::new(open_initialized_producer_outbox(temp.path(), policy));
        let producer = por_producer(Arc::clone(&outbox));
        let first = match producer
            .enqueue_terminal(provider(7), verified_por(marker))
            .expect("first terminal")
        {
            ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
            | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
        };
        let second = match producer
            .enqueue_terminal(provider(8), verified_por(marker.saturating_add(1)))
            .expect("second terminal")
        {
            ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
            | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
        };
        let baseline = ReputationFinalizedIdentityV1 {
            height: 9,
            block_hash: [0xA5; 32],
        };
        outbox
            .begin_submission(first, baseline)
            .expect("begin first");
        outbox
            .begin_submission(second, baseline)
            .expect("begin second");
        outbox
            .acknowledge_committed(first, first_committed)
            .expect("commit first");
        let durable_before = durable_journal_checkpoint_snapshot(temp.path(), outbox.as_ref());
        let (checkpoint_before, generation_before, store_calls_before) = {
            let state = outbox.state.lock().expect("producer state");
            (
                state.checkpoint.clone(),
                state.mutation_generation,
                outbox.store_commit_calls.load(Ordering::Relaxed),
            )
        };

        assert!(
            matches!(
                outbox.acknowledge_committed(second, conflicting),
                Err(ReputationRuntimeError::JournalAcknowledgementConflict)
            ),
            "{label} must fail before tombstone compaction"
        );
        assert_eq!(
            durable_journal_checkpoint_snapshot(temp.path(), outbox.as_ref()),
            durable_before,
            "{label} changed durable bytes or fingerprint"
        );
        let state = outbox.state.lock().expect("producer state after conflict");
        assert_eq!(
            state.checkpoint, checkpoint_before,
            "{label} changed checkpoint or replay floor"
        );
        assert_eq!(state.mutation_generation, generation_before);
        assert_eq!(
            outbox.store_commit_calls.load(Ordering::Relaxed),
            store_calls_before
        );
    }
}

#[test]
fn journal_checkpoint_byte_ceiling_binary_search_preserves_exact_replay_tombstones() {
    let temp = TempDir::new().expect("tempdir");
    let mut policy = producer_policy();
    policy.max_attempts = 1;
    policy.checkpoint_max_bytes = REPUTATION_RUNTIME_MIN_CHECKPOINT_BYTES_V1;
    let policy_digest = policy.digest().expect("producer policy digest");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        policy.clone(),
    ));

    let authority_policy = policy.authority_policy.clone();
    let observed_outcome = verified_por(0x31);
    let observed_entry = ReputationJournalEntryV1::try_new(
        provider(6),
        authority_policy
            .canonical_digest()
            .expect("authority policy digest"),
        authority_policy.por_recorder_authority,
        observed_outcome.decided_at_unix_ms,
        None,
        ReputationJournalPayloadV1::PorTerminal(observed_outcome),
    )
    .expect("observed journal entry");
    outbox
        .reconcile_finalized_journal_page(ReputationJournalFinalizedEventPageV1 {
            finalized_cursor: ReputationJournalFinalizedCursorV1 {
                height: 10,
                block_hash: [0xD3; 32],
                finalized_at_unix_ms: FINALIZED_AT_MS.saturating_add(100),
            },
            events: vec![finalized_journal_event(
                1,
                10,
                [0xD3; 32],
                0,
                observed_entry,
            )],
            has_more: false,
            next_after: None,
        })
        .expect("retain observed tombstone");

    let token_producer = stream_token_producer(Arc::clone(&outbox));
    let mut head_event_id = ReputationJournalEventIdV1::ZERO;
    for sequence in 1_u8..=17 {
        let mut token = counted_token(0x97, sequence);
        token.binding.gateway_sequence = u64::from(sequence);
        head_event_id = match token_producer
            .enqueue_authenticated_validation(provider(9), token)
            .expect("token admission")
        {
            StreamTokenReputationAdmissionOutcomeV1::Enqueued(
                ReputationJournalEnqueueOutcomeV1::Inserted { event_id },
            ) => event_id,
            other => panic!("unexpected token admission: {other:?}"),
        };
    }

    let por_producer = por_producer(Arc::clone(&outbox));
    let completed_event_id = match por_producer
        .enqueue_terminal(provider(7), verified_por(0x32))
        .expect("local PoR row")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    outbox
        .begin_submission(
            completed_event_id,
            ReputationFinalizedIdentityV1 {
                height: 10,
                block_hash: [0xD3; 32],
            },
        )
        .expect("begin local PoR submission");
    outbox
        .acknowledge_committed(
            completed_event_id,
            ReputationCommittedEventIdentityV1 {
                sequence: 2,
                block_height: 11,
                block_hash: [0xD4; 32],
                event_index: 0,
            },
        )
        .expect("retain completed tombstone");

    let dead_letter_event_id = match por_producer
        .enqueue_terminal(provider(8), verified_por(0x33))
        .expect("dead-letter PoR row")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    outbox
        .begin_submission(
            dead_letter_event_id,
            ReputationFinalizedIdentityV1 {
                height: 11,
                block_hash: [0xD4; 32],
            },
        )
        .expect("begin terminal PoR submission");
    assert!(matches!(
        outbox
            .record_not_submitted(dead_letter_event_id, [0xE3; 32])
            .expect("dead-letter failed PoR"),
        ReputationJournalDeliveryOutcomeV1::DeadLettered { attempts: 1 }
    ));

    let original = outbox
        .state
        .lock()
        .expect("producer state")
        .checkpoint
        .clone();
    assert_eq!(original.observed.len(), 1);
    assert_eq!(original.completed.len(), 1);
    assert_eq!(original.dead_letters.len(), 1);
    assert_eq!(original.stream_token_gateway_admissions.len(), 17);
    let original_pending = original.pending.clone();
    let original_completed = original.completed.clone();
    let original_observed = original.observed.clone();
    let original_dead_letters = original.dead_letters.clone();
    let original_heads = original.stream_token_gateway_heads.clone();

    // Derive the minimal fitting prefix independently from the production
    // search, plan, and eviction helpers. The fixture fixes sequences
    // 1..=16 as evictable oldest-to-newest and sequence 17 as the head.
    const EXPECTED_PREFIX: usize = 9;
    let expected_eviction_order = (1_u64..17)
        .map(|sequence| {
            original
                .stream_token_gateway_admissions
                .iter()
                .find(|admission| admission.binding.gateway_sequence == sequence)
                .expect("hard-coded non-head admission")
                .event_id
        })
        .collect::<Vec<_>>();
    let mut iterative = original.clone();
    let mut iterative_lengths = vec![
        norito::core::encoded_frame_len(&iterative).expect("measure original checkpoint frame"),
    ];
    let mut expected = None;
    for (index, event_id) in expected_eviction_order.iter().copied().enumerate() {
        let position = iterative
            .stream_token_gateway_admissions
            .iter()
            .position(|admission| admission.event_id == event_id)
            .expect("hard-coded admission remains");
        iterative.stream_token_gateway_admissions.remove(position);
        iterative_lengths.push(
            norito::core::encoded_frame_len(&iterative)
                .expect("measure iterative checkpoint frame"),
        );
        if index + 1 == EXPECTED_PREFIX {
            expected = Some(iterative.clone());
        }
    }
    assert_eq!(iterative.stream_token_gateway_admissions.len(), 1);
    assert!(
        iterative_lengths
            .windows(2)
            .all(|adjacent| adjacent[0] > adjacent[1]),
        "each complete admission removal must strictly reduce the frame"
    );
    let expected = expected.expect("capture independently compacted checkpoint");
    let ceiling =
        u64::try_from(iterative_lengths[EXPECTED_PREFIX]).expect("fixture length fits u64");
    assert!(
        u64::try_from(iterative_lengths[EXPECTED_PREFIX - 1]).expect("fixture length fits u64")
            > ceiling,
        "the preceding prefix must remain over the selected ceiling"
    );

    let eviction_plan = stream_token_admission_eviction_plan(&original);
    assert_eq!(eviction_plan, expected_eviction_order);
    let search = smallest_stream_token_admission_eviction_prefix(
        &original,
        &eviction_plan,
        ceiling,
        iterative_lengths[0],
    )
    .expect("find smallest fitting admission prefix");
    assert_eq!(search.prefix, EXPECTED_PREFIX);
    let mut ceiling_log2 = 0;
    let mut covered = 1;
    while covered < eviction_plan.len() {
        covered *= 2;
        ceiling_log2 += 1;
    }
    assert!(
        search.probes <= ceiling_log2 + 1,
        "full-plan qualification plus binary search must be logarithmic"
    );

    let (bounded, bounded_bytes) =
        encode_bounded_journal_checkpoint(original.clone(), &policy, policy_digest, ceiling)
            .expect("evict the independently minimal admission prefix");
    assert_eq!(bounded, expected);
    assert_eq!(
        bounded_bytes.len(),
        norito::core::encoded_frame_len(&bounded).expect("measure exact bounded frame")
    );
    assert_eq!(
        bounded_bytes,
        norito::to_bytes(&expected).expect("encode exact expected checkpoint")
    );
    assert_eq!(bounded.pending, original_pending);
    assert_eq!(bounded.completed, original_completed);
    assert_eq!(bounded.observed, original_observed);
    assert_eq!(bounded.dead_letters, original_dead_letters);
    assert_eq!(bounded.stream_token_gateway_heads, original_heads);
    let head = bounded
        .stream_token_gateway_heads
        .first()
        .expect("gateway head");
    assert_eq!(head.event_id, head_event_id);
    assert!(
        bounded
            .stream_token_gateway_admissions
            .iter()
            .any(|admission| admission.binding == head.binding
                && admission.event_id == head.event_id),
        "the canonical head admission must remain pinned"
    );
    assert_eq!(
        decode_journal_checkpoint(&bounded_bytes, &policy, policy_digest)
            .expect("decode bounded checkpoint"),
        bounded
    );

    let irreducible = iterative;
    let mut irreducible_probe = irreducible.clone();
    assert!(!evict_oldest_non_head_stream_token_admission(
        &mut irreducible_probe
    ));
    assert_eq!(irreducible.pending, original_pending);
    assert_eq!(irreducible.completed, original_completed);
    assert_eq!(irreducible.observed, original_observed);
    assert_eq!(irreducible.dead_letters, original_dead_letters);
    assert_eq!(irreducible.stream_token_gateway_heads, original_heads);
    let irreducible_ceiling = u64::try_from(
        norito::core::encoded_frame_len(&irreducible).expect("measure irreducible checkpoint"),
    )
    .expect("fixture length fits u64")
    .saturating_sub(1);
    assert!(matches!(
        encode_bounded_journal_checkpoint(
            original.clone(),
            &policy,
            policy_digest,
            irreducible_ceiling,
        ),
        Err(ReputationRuntimeError::CheckpointTooLarge)
    ));
    assert_eq!(original.completed, original_completed);
    assert_eq!(original.observed, original_observed);
}

#[test]
fn publication_reconciler_retains_exact_successor_snapshots_across_restart() {
    let projector_root = TempDir::new().expect("projector root");
    let publication_root = TempDir::new().expect("publication root");
    let trust = trust_policy();
    let projector = Arc::new(
        ReputationIngestService::open(projector_root.path(), ingest_policy(&trust))
            .expect("projector"),
    );
    let policy = publication_policy(&trust);
    let reconciler = open_publication_reconciler(
        publication_root.path(),
        Arc::clone(&projector),
        trust.clone(),
        policy.clone(),
    );

    let first = signed_snapshot(&trust, [0xB8; 16], None, FINALIZED_AT_MS / 1_000);
    let first_delivery = signing_delivery(&first);
    reconciler
        .store_signed_result(&first_delivery, first.clone())
        .expect("stage first signed result");
    let first_digest = signed_result_digest(&first).expect("first signed result digest");
    let (first_acknowledgement, first_readback) = governance_readback(
        &policy,
        first_delivery.sequence,
        first_delivery.material_digest,
        first_digest,
        &first,
    );
    let first_public_readback = first_readback
        .reconstruct_readback(&first)
        .expect("reconstruct first Governance DAG readback");
    reconciler
        .store_governance_readback(first_acknowledgement, first_readback)
        .expect("store first Governance DAG readback");
    reconciler
        .complete_publication(first_acknowledgement)
        .expect("complete first publication");

    let unlinked = signed_snapshot(&trust, [0xBA; 16], None, FINALIZED_AT_MS / 1_000 + 1);
    let unlinked_delivery = signing_delivery(&unlinked);
    assert!(matches!(
        reconciler.store_signed_result(&unlinked_delivery, unlinked),
        Err(ReputationRuntimeError::PublicationCheckpointConflict)
    ));

    let second = signed_snapshot(
        &trust,
        [0xB9; 16],
        Some(first.snapshot.snapshot_id),
        FINALIZED_AT_MS / 1_000 + 1,
    );
    let second_delivery = signing_delivery(&second);
    reconciler
        .store_signed_result(&second_delivery, second.clone())
        .expect("stage successor signed result");
    let staged_status = reconciler.status().expect("staged successor status");
    assert!(staged_status.signed_result_staged);
    assert!(!staged_status.governance_acknowledged);
    assert!(!staged_status.complete);
    assert_eq!(
        reconciler
            .committed_snapshot_by_id(first.snapshot.snapshot_id)
            .expect("lookup first while successor is staged"),
        Some(first.snapshot.clone()),
        "staging a successor must not mutate committed history"
    );
    assert_eq!(
        reconciler
            .committed_read_projection()
            .expect("projection while successor is staged")
            .latest
            .as_ref()
            .map(|committed| committed.signed_result.snapshot.snapshot_id),
        Some(first.snapshot.snapshot_id)
    );

    let second_digest = signed_result_digest(&second).expect("second signed result digest");
    let (second_acknowledgement, second_readback) = governance_readback_after(
        &policy,
        second_delivery.sequence,
        second_delivery.material_digest,
        second_digest,
        &second,
        Some(&first_public_readback),
    );
    reconciler
        .store_governance_readback(second_acknowledgement, second_readback)
        .expect("store successor Governance DAG readback");
    let acknowledged_status = reconciler.status().expect("acknowledged successor status");
    assert!(acknowledged_status.signed_result_staged);
    assert!(acknowledged_status.governance_acknowledged);
    assert!(!acknowledged_status.complete);
    reconciler
        .complete_publication(second_acknowledgement)
        .expect("complete successor publication");
    let completed_status = reconciler.status().expect("completed successor status");
    assert!(!completed_status.signed_result_staged);
    assert!(completed_status.governance_acknowledged);
    assert!(completed_status.complete);

    let projection = reconciler
        .committed_read_projection()
        .expect("successor projection");
    assert_eq!(projection.events.len(), 2);
    assert_eq!(
        projection
            .latest
            .as_ref()
            .map(|committed| committed.signed_result.snapshot.snapshot_id),
        Some(second.snapshot.snapshot_id)
    );
    assert_eq!(
        reconciler
            .committed_snapshot_by_id(first.snapshot.snapshot_id)
            .expect("lookup retained predecessor"),
        Some(first.snapshot.clone())
    );
    assert_eq!(
        reconciler
            .committed_snapshot_by_id(second.snapshot.snapshot_id)
            .expect("lookup retained successor"),
        Some(second.snapshot.clone())
    );
    drop(reconciler);

    let restored =
        open_publication_reconciler(publication_root.path(), projector, trust, policy);
    assert_eq!(
        restored
            .committed_snapshot_by_id(first.snapshot.snapshot_id)
            .expect("lookup restored predecessor"),
        Some(first.snapshot)
    );
    assert_eq!(
        restored
            .committed_snapshot_by_id(second.snapshot.snapshot_id)
            .expect("lookup restored successor"),
        Some(second.snapshot)
    );
}

