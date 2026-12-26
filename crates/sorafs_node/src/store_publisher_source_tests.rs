// Publisher staging remains separate from admitted storage across partial uploads and restart.

fn publisher_chunk_request(
    header: &PublisherSourceHeaderV1,
    digest: [u8; 32],
    index: u32,
    bytes: &[u8],
) -> PublisherSourceChunkRequestV1 {
    PublisherSourceChunkRequestV1 {
        provider_id: header.provider_id,
        order_id: header.order_id,
        assignment_revision: header.assignment_revision,
        manifest_digest: *header.verify().unwrap().0.digest().unwrap().as_bytes(),
        header_digest: digest,
        upload: sorafs_car::publisher::PublisherSourceUploadV1 {
            index,
            bytes: bytes.to_vec(),
        },
    }
}

#[test]
fn publisher_source_survives_restart_without_serving_before_finalized_ingest() {
    let temp = TempDir::new().unwrap();
    let now = crate::unix_now_secs();
    let provider = [0x31; 32];
    let order = [0x42; 32];
    let config = StorageConfig::builder()
        .enabled(true)
        .data_dir(canonical_temp_path(&temp).join("storage"))
        .provider_id(Some(iroha_data_model::sorafs::capacity::ProviderId::new(
            provider,
        )))
        .build();
    let payload = b"publisher bootstrap without any replica";
    let plan = single_file_plan(payload).unwrap();
    let manifest = manifest_builder_for_plan(payload, &plan)
        .pin_policy(PinPolicy {
            retention_epoch: now + 1000,
            ..PinPolicy::default()
        })
        .build()
        .unwrap();
    let header = PublisherSourceHeaderV1::new(provider, order, 1, &manifest, &plan).unwrap();
    let auth = crate::FinalizedProviderIngestAuthorizationV1::from_finalized_state(
        1,
        [9; 32],
        provider,
        order,
        *manifest.digest().unwrap().as_bytes(),
        manifest.root_cid.clone(),
        canonical_profile_handle(&manifest),
        manifest.chunk_digest_sha3_256,
        manifest.por_root,
        manifest.content_length,
    )
    .unwrap();
    let backend = StorageBackend::new(config.clone()).unwrap();
    let digest = backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    assert_eq!(backend.manifest_count(), 0);
    assert_eq!(
        backend
            .ingest_staged_publisher_source(&auth, 1, &mut || Ok(()))
            .unwrap(),
        None
    );
    assert!(
        backend
            .stage_publisher_source_chunk(
                &publisher_chunk_request(&header, [0; 32], 0, payload),
                now
            )
            .is_err()
    );
    assert!(
        backend
            .stage_publisher_source_chunk(
                &PublisherSourceChunkRequestV1 {
                    assignment_revision: 2,
                    ..publisher_chunk_request(&header, digest, 0, payload)
                },
                now
            )
            .is_err()
    );
    assert!(
        backend
            .stage_publisher_source_chunk(
                &publisher_chunk_request(&header, digest, 0, payload),
                now + 901
            )
            .is_err()
    );
    assert!(
        backend
            .stage_publisher_source_chunk(
                &publisher_chunk_request(&header, digest, 0, b"substitute"),
                now
            )
            .is_err()
    );
    backend
        .stage_publisher_source_chunk(&publisher_chunk_request(&header, digest, 0, payload), now)
        .unwrap();
    assert_eq!(backend.manifest_count(), 0);
    drop(backend);
    let backend = StorageBackend::new(config).unwrap();
    assert_eq!(backend.manifest_count(), 0);
    let id = backend
        .ingest_staged_publisher_source(&auth, 1, &mut || Ok(()))
        .unwrap()
        .unwrap();
    assert_eq!(
        backend.read_payload_range(&id, 0, payload.len()).unwrap(),
        payload
    );
    assert!(
        !backend
            .root_dir
            .join(PUBLISHER_SOURCE_DIR_V1)
            .join(hex::encode(order))
            .exists()
    );
}

#[test]
fn publisher_source_quota_and_revision_changes_discard_unadmitted_old_chunks() {
    let temp = TempDir::new().unwrap();
    let now = crate::unix_now_secs();
    let provider = [0x31; 32];
    let config = StorageConfig::builder()
        .enabled(true)
        .data_dir(canonical_temp_path(&temp).join("storage"))
        .provider_id(Some(iroha_data_model::sorafs::capacity::ProviderId::new(
            provider,
        )))
        .max_pins(1)
        .max_capacity_bytes(iroha_config::base::util::Bytes(16384))
        .build();
    let backend = StorageBackend::new(config).unwrap();
    let payload = b"bounded initial source";
    let plan = single_file_plan(payload).unwrap();
    let manifest = manifest_builder_for_plan(payload, &plan)
        .pin_policy(PinPolicy {
            retention_epoch: now + 1000,
            ..PinPolicy::default()
        })
        .build()
        .unwrap();
    let header = PublisherSourceHeaderV1::new(provider, [1; 32], 1, &manifest, &plan).unwrap();
    let digest = backend
        .stage_publisher_source(&header, now + 100, now)
        .unwrap();
    backend
        .stage_publisher_source_chunk(&publisher_chunk_request(&header, digest, 0, payload), now)
        .unwrap();
    let other = PublisherSourceHeaderV1 {
        order_id: [2; 32],
        ..header.clone()
    };
    assert!(matches!(
        backend.stage_publisher_source(&other, now + 100, now),
        Err(StorageError::PinLimitReached { .. })
    ));
    let next = PublisherSourceHeaderV1 {
        assignment_revision: 2,
        ..header.clone()
    };
    let next_digest = backend
        .stage_publisher_source(&next, now + 100, now)
        .unwrap();
    assert_ne!(next_digest, digest);
    assert!(
        !backend
            .root_dir
            .join(PUBLISHER_SOURCE_DIR_V1)
            .join(hex::encode(header.order_id))
            .join("chunk-00000000")
            .exists()
    );
    assert!(
        backend
            .stage_publisher_source(&header, now + 100, now)
            .is_err()
    );
    // An independently finalized epoch beyond the deadline releases abandoned staging.
    backend
        .stage_publisher_source(&other, now + 200, now + 101)
        .unwrap();
    assert_eq!(backend.manifest_count(), 0);
}

#[test]
fn a_damaged_session_or_stray_file_does_not_block_other_publishers() {
    let payload = b"one bad session must not stop the others";
    let (_temp, backend, header, _) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    let root = backend.root_dir.join(PUBLISHER_SOURCE_DIR_V1);
    let damaged = root.join(hex::encode(header.order_id));
    fs::write(damaged.join(PUBLISHER_SOURCE_METADATA_V1), b"not Norito").unwrap();
    let stray = root.join(".DS_Store");
    fs::write(&stray, b"desktop metadata").unwrap();

    let other = PublisherSourceHeaderV1 {
        order_id: [0x43; 32],
        ..header.clone()
    };
    let digest = backend
        .stage_publisher_source(&other, now + 900, now)
        .unwrap();
    backend
        .stage_publisher_source_chunk(&publisher_chunk_request(&other, digest, 0, payload), now)
        .unwrap();
    assert!(!damaged.exists(), "unadmitted damaged bytes are discarded");
    assert!(stray.is_file(), "an unknown file is left alone");
    // The affected publisher starts over instead of waiting for the deadline.
    backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
}

#[test]
fn a_damaged_staged_chunk_is_uploaded_again() {
    let payload = b"a damaged chunk is a missing chunk";
    let (_temp, backend, header, authorization) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let digest = backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    let request = publisher_chunk_request(&header, digest, 0, payload);
    backend.stage_publisher_source_chunk(&request, now).unwrap();
    let progress = || {
        backend
            .publisher_source_progress(
                header.provider_id,
                header.order_id,
                authorization.manifest_digest(),
                1,
                now + 900,
            )
            .unwrap()
    };
    assert_eq!(progress(), PublisherSourceProgressV1::Available);
    let chunk = backend
        .root_dir
        .join(PUBLISHER_SOURCE_DIR_V1)
        .join(hex::encode(header.order_id))
        .join("chunk-00000000");
    let mut same_length = payload.to_vec();
    same_length[0] ^= 1;
    for damage in [&same_length[..], b"short", &[0; 200]] {
        fs::write(&chunk, damage).unwrap();
        assert_eq!(progress(), PublisherSourceProgressV1::NeedsChunk(0));
        backend.stage_publisher_source_chunk(&request, now).unwrap();
        assert_eq!(progress(), PublisherSourceProgressV1::Available);
    }
}

#[test]
fn ingest_discards_a_damaged_session_so_the_worker_can_fetch_remotely() {
    let payload = b"damaged staging falls back to another replica";
    for damage_metadata in [false, true] {
        let (_temp, backend, header, authorization) = publisher_source_fixture(payload);
        let now = crate::unix_now_secs();
        let digest = backend
            .stage_publisher_source(&header, now + 900, now)
            .unwrap();
        backend
            .stage_publisher_source_chunk(
                &publisher_chunk_request(&header, digest, 0, payload),
                now,
            )
            .unwrap();
        let session = backend
            .root_dir
            .join(PUBLISHER_SOURCE_DIR_V1)
            .join(hex::encode(header.order_id));
        fs::write(
            session.join(if damage_metadata {
                PUBLISHER_SOURCE_METADATA_V1
            } else {
                "chunk-00000000"
            }),
            vec![0; payload.len()],
        )
        .unwrap();
        assert_eq!(
            backend
                .ingest_staged_publisher_source(&authorization, 1, &mut || Ok(()))
                .unwrap(),
            None
        );
        assert!(!session.exists());
        assert_eq!(backend.manifest_count(), 0);
        assert_eq!(
            backend.available_capacity(),
            backend.config.max_capacity_bytes().0
        );
    }
}

#[test]
fn expired_sessions_are_reclaimed_without_another_publisher() {
    let (_temp, backend, header, _) = publisher_source_fixture(b"an idle node keeps no scratch");
    let now = crate::unix_now_secs();
    backend.reclaim_expired_publisher_sources(now).unwrap();
    backend
        .stage_publisher_source(&header, now + 100, now)
        .unwrap();
    let session = backend
        .root_dir
        .join(PUBLISHER_SOURCE_DIR_V1)
        .join(hex::encode(header.order_id));
    backend
        .reclaim_expired_publisher_sources(now + 100)
        .unwrap();
    assert!(session.is_dir(), "the deadline epoch itself is still valid");
    let held = backend.publisher_sources.lock().unwrap();
    backend
        .reclaim_expired_publisher_sources(now + 101)
        .unwrap();
    assert!(session.is_dir(), "a sweep never waits for the staging area");
    drop(held);
    backend
        .reclaim_expired_publisher_sources(now + 101)
        .unwrap();
    assert!(!session.exists());
}

#[test]
fn other_publishers_continue_while_a_staged_source_is_ingested() {
    let payload = b"one long ingest must not hold up every publisher";
    let (_temp, backend, header, authorization) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let digest = backend
        .stage_publisher_source(&header, now + 100, now)
        .unwrap();
    let upload = publisher_chunk_request(&header, digest, 0, payload);
    backend.stage_publisher_source_chunk(&upload, now).unwrap();
    let session = backend
        .root_dir
        .join(PUBLISHER_SOURCE_DIR_V1)
        .join(hex::encode(header.order_id));
    let manifest = *header.verify().unwrap().0.digest().unwrap().as_bytes();
    let (reached, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let node = &backend;
    let ingested = thread::scope(|scope| {
        let ingest = scope.spawn(move || {
            let mut calls = 0;
            node.ingest_staged_publisher_source(&authorization, 1, &mut || {
                calls += 1;
                if calls == 2 {
                    reached.send(()).unwrap();
                    // A limit turns a deadlock or an earlier failure into a failed test.
                    released.recv_timeout(Duration::from_secs(60)).unwrap();
                }
                Ok(())
            })
        });
        waiting.recv_timeout(Duration::from_secs(30)).unwrap();
        // Another assignment stages its header and bytes.
        let other = PublisherSourceHeaderV1 {
            order_id: [0x77; 32],
            ..header.clone()
        };
        let other_digest = node.stage_publisher_source(&other, now + 100, now).unwrap();
        node.stage_publisher_source_chunk(
            &publisher_chunk_request(&other, other_digest, 0, payload),
            now,
        )
        .unwrap();
        // The session being ingested stays exactly as it is.
        assert_eq!(
            node.publisher_source_progress(
                header.provider_id,
                header.order_id,
                manifest,
                1,
                now + 100
            )
            .unwrap(),
            PublisherSourceProgressV1::Available
        );
        let chunk = session.join("chunk-00000000");
        let before = fs::metadata(&chunk).unwrap().modified().unwrap();
        node.stage_publisher_source_chunk(&upload, now).unwrap();
        assert_eq!(fs::metadata(&chunk).unwrap().modified().unwrap(), before);
        let successor = PublisherSourceHeaderV1 {
            assignment_revision: 2,
            ..header.clone()
        };
        assert!(
            node.stage_publisher_source(&successor, now + 100, now)
                .is_err()
        );
        node.reclaim_expired_publisher_sources(now + 101).unwrap();
        assert!(session.is_dir(), "a sweep leaves the ingested session");
        assert!(!session.with_file_name("77".repeat(32)).exists());
        release.send(()).unwrap();
        ingest.join().unwrap().unwrap().unwrap()
    });
    assert_eq!(
        backend
            .read_payload_range(&ingested, 0, payload.len())
            .unwrap(),
        payload
    );
    assert!(!session.exists());
    // A finished or refused ingest leaves nothing marked.
    assert!(
        backend
            .publisher_sources
            .lock()
            .unwrap()
            .ingesting
            .is_empty()
    );
}

fn publisher_source_fixture(
    payload: &[u8],
) -> (
    TempDir,
    StorageBackend,
    PublisherSourceHeaderV1,
    crate::FinalizedProviderIngestAuthorizationV1,
) {
    let temp = TempDir::new().unwrap();
    let provider = [0x31; 32];
    let order = [0x42; 32];
    let config = StorageConfig::builder()
        .enabled(true)
        .data_dir(canonical_temp_path(&temp).join("storage"))
        .provider_id(Some(iroha_data_model::sorafs::capacity::ProviderId::new(
            provider,
        )))
        .max_pins(64)
        .build();
    let plan = single_file_plan(payload).unwrap();
    let manifest = manifest_builder_for_plan(payload, &plan)
        .pin_policy(PinPolicy {
            retention_epoch: crate::unix_now_secs() + 1000,
            ..PinPolicy::default()
        })
        .build()
        .unwrap();
    let header = PublisherSourceHeaderV1::new(provider, order, 1, &manifest, &plan).unwrap();
    let authorization = crate::FinalizedProviderIngestAuthorizationV1::from_finalized_state(
        1,
        [9; 32],
        provider,
        order,
        *manifest.digest().unwrap().as_bytes(),
        manifest.root_cid.clone(),
        canonical_profile_handle(&manifest),
        manifest.chunk_digest_sha3_256,
        manifest.por_root,
        manifest.content_length,
    )
    .unwrap();
    let backend = StorageBackend::new(config).unwrap();
    (temp, backend, header, authorization)
}

#[test]
fn publisher_source_observation_survives_restart_and_preserves_chunks_until_native_ingest() {
    use PublisherSourceProgressV1::{Available, NeedsChunk, NeedsHeader};
    let payload = vec![0x5a; 1024 * 1024 + 1];
    let (_temp, backend, header, authorization) = publisher_source_fixture(&payload);
    assert!(header.chunks.len() >= 3);
    let now = crate::unix_now_secs();
    let deadline = now + 900;
    let progress = |backend: &StorageBackend, revision, end| {
        backend.publisher_source_progress(
            header.provider_id,
            header.order_id,
            authorization.manifest_digest(),
            revision,
            end,
        )
    };
    assert_eq!(progress(&backend, 1, deadline).unwrap(), NeedsHeader);
    let digest = backend
        .stage_publisher_source(&header, deadline, now)
        .unwrap();
    let upload = |index: usize| {
        let chunk = &header.chunks[index];
        let offset = chunk.offset as usize;
        publisher_chunk_request(
            &header,
            digest,
            index as u32,
            &payload[offset..offset + chunk.length as usize],
        )
    };
    assert_eq!(progress(&backend, 1, deadline).unwrap(), NeedsChunk(0));
    backend
        .stage_publisher_source_chunk(&upload(0), now)
        .unwrap();
    // A later chunk can already exist from an independent upload or a prior crash.
    backend
        .stage_publisher_source_chunk(&upload(2), now)
        .unwrap();
    let chunk = backend
        .root_dir
        .join(PUBLISHER_SOURCE_DIR_V1)
        .join(hex::encode(header.order_id))
        .join("chunk-00000000");
    let original = RetainedFile::open_regular(&chunk)
        .unwrap()
        .snapshot()
        .unwrap();
    let config = backend.config.clone();
    drop(backend);
    let backend = StorageBackend::new(config).unwrap();
    for _ in 0..2 {
        assert_eq!(progress(&backend, 1, deadline).unwrap(), NeedsChunk(1));
    }
    assert_eq!(progress(&backend, 2, deadline).unwrap(), NeedsHeader);
    assert_eq!(progress(&backend, 1, deadline + 1).unwrap(), NeedsHeader);
    assert!(progress(&backend, 1, now - 1).is_err());
    assert_eq!(
        backend
            .publisher_source_progress(header.provider_id, header.order_id, [0x11; 32], 1, deadline)
            .unwrap(),
        NeedsHeader
    );
    assert!(
        backend
            .publisher_source_progress(
                [0x11; 32],
                header.order_id,
                authorization.manifest_digest(),
                1,
                deadline
            )
            .is_err()
    );
    backend
        .stage_publisher_source_chunk(&upload(1), now)
        .unwrap();
    for index in 3..header.chunks.len() {
        assert_eq!(progress(&backend, 1, deadline).unwrap(), NeedsChunk(index));
        backend
            .stage_publisher_source_chunk(&upload(index), now)
            .unwrap();
    }
    assert_eq!(progress(&backend, 1, deadline).unwrap(), Available);
    assert_eq!(
        RetainedFile::open_regular(&chunk)
            .unwrap()
            .snapshot()
            .unwrap(),
        original
    );
    assert_eq!(backend.manifest_count(), 0);
    write_atomic(&chunk, &vec![0x11; header.chunks[0].length as usize]).unwrap();
    assert_eq!(progress(&backend, 1, deadline).unwrap(), NeedsChunk(0));
    backend
        .stage_publisher_source_chunk(&upload(0), now)
        .unwrap();
    backend
        .ingest_staged_publisher_source(&authorization, 1, &mut || Ok(()))
        .unwrap()
        .unwrap();
    assert!(!chunk.exists());
    assert_eq!(progress(&backend, 1, deadline).unwrap(), Available);
}

#[test]
fn publisher_source_reloads_verified_metadata_once_after_restart_for_multiple_chunks() {
    let payload = vec![0x5a; 1024 * 1024 + 1];
    let (_temp, backend, header, _) = publisher_source_fixture(&payload);
    assert!(header.chunks.len() >= 3);
    let now = crate::unix_now_secs();
    let digest = backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    assert_eq!(digest, header.canonical_digest().unwrap());
    let config = backend.config.clone();
    drop(backend);
    let backend = StorageBackend::new(config).unwrap();
    for (index, chunk) in header.chunks.iter().enumerate() {
        let offset = chunk.offset as usize;
        backend
            .stage_publisher_source_chunk(
                &publisher_chunk_request(
                    &header,
                    digest,
                    index as u32,
                    &payload[offset..offset + chunk.length as usize],
                ),
                now,
            )
            .unwrap();
    }
    let first = &header.chunks[0];
    let valid = publisher_chunk_request(&header, digest, 0, &payload[..first.length as usize]);
    for wrong in [
        PublisherSourceChunkRequestV1 {
            provider_id: [0x88; 32],
            ..valid.clone()
        },
        PublisherSourceChunkRequestV1 {
            manifest_digest: [0x88; 32],
            ..valid.clone()
        },
        PublisherSourceChunkRequestV1 {
            header_digest: [0x88; 32],
            ..valid.clone()
        },
        PublisherSourceChunkRequestV1 {
            assignment_revision: 2,
            ..valid.clone()
        },
    ] {
        assert!(backend.stage_publisher_source_chunk(&wrong, now).is_err());
    }
    backend.stage_publisher_source_chunk(&valid, now).unwrap();
    assert_eq!(backend.publisher_sources.lock().unwrap().loads, 1);
    assert_eq!(backend.manifest_count(), 0);
}

#[test]
fn publisher_source_cache_rejects_replaced_metadata_before_publishing_chunk() {
    let payload = b"metadata identity belongs to the verified session";
    let (_temp, backend, header, _) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let digest = backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    let path = backend
        .root_dir
        .join(PUBLISHER_SOURCE_DIR_V1)
        .join(hex::encode(header.order_id));
    let metadata = path.join(PUBLISHER_SOURCE_METADATA_V1);
    let bytes = fs::read(&metadata).unwrap();
    // Even an identical replacement is a different durable file and must not reuse its old cache.
    write_atomic(&metadata, &bytes).unwrap();
    let request = publisher_chunk_request(&header, digest, 0, payload);
    assert!(backend.stage_publisher_source_chunk(&request, now).is_err());
    assert!(!path.join("chunk-00000000").exists());
    assert!(backend.publisher_sources.lock().unwrap().entries.is_empty());
    // A later request may independently decode and authenticate the replacement.
    backend.stage_publisher_source_chunk(&request, now).unwrap();
    assert_eq!(backend.publisher_sources.lock().unwrap().loads, 1);
}

#[test]
fn publisher_source_cache_evicts_at_fixed_session_bound_and_reloads_evicted_session() {
    let payload = b"bounded cached source inventory";
    let (_temp, backend, base, _) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let mut headers = Vec::new();
    for ordinal in 1..=PUBLISHER_SOURCE_CACHE_ENTRIES_V1 + 3 {
        let header = PublisherSourceHeaderV1 {
            order_id: [ordinal as u8; 32],
            ..base.clone()
        };
        backend
            .stage_publisher_source(&header, now + 900, now)
            .unwrap();
        headers.push(header);
    }
    let (evicted, loads) = {
        let cache = backend.publisher_sources.lock().unwrap();
        assert_eq!(cache.entries.len(), PUBLISHER_SOURCE_CACHE_ENTRIES_V1);
        assert_eq!(
            cache.encoded_bytes,
            cache
                .entries
                .values()
                .map(|(_, source)| source.encoded_bytes)
                .sum::<u64>()
        );
        assert!(
            cache.encoded_bytes
                <= PUBLISHER_SOURCE_CACHE_BYTES_V1.min(backend.config.max_capacity_bytes().0)
        );
        (
            headers
                .iter()
                .find(|header| !cache.entries.contains_key(&header.order_id))
                .unwrap()
                .clone(),
            cache.loads,
        )
    };
    backend
        .stage_publisher_source_chunk(
            &publisher_chunk_request(&evicted, evicted.canonical_digest().unwrap(), 0, payload),
            now,
        )
        .unwrap();
    let cache = backend.publisher_sources.lock().unwrap();
    assert_eq!(cache.loads, loads + 1);
    assert_eq!(cache.entries.len(), PUBLISHER_SOURCE_CACHE_ENTRIES_V1);
    assert!(cache.entries.contains_key(&evicted.order_id));
}

#[test]
fn publisher_source_ingest_rejects_old_revision_and_authority_loss_before_admission() {
    let payload = b"an upload never authorizes its own native completion";
    let (_temp, backend, header, authorization) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let digest = backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    backend
        .stage_publisher_source_chunk(&publisher_chunk_request(&header, digest, 0, payload), now)
        .unwrap();
    assert!(
        backend
            .ingest_staged_publisher_source(&authorization, 2, &mut || Ok(()))
            .is_err()
    );
    let mut calls = 0;
    let mut revoke_during_read = || {
        calls += 1;
        if calls >= 3 {
            Err(publisher_source_rejected())
        } else {
            Ok(())
        }
    };
    assert!(
        backend
            .ingest_staged_publisher_source(&authorization, 1, &mut revoke_during_read)
            .is_err()
    );
    assert!(calls >= 3);
    assert_eq!(backend.manifest_count(), 0);
    assert!(
        backend
            .root_dir
            .join(PUBLISHER_SOURCE_DIR_V1)
            .join(hex::encode(header.order_id))
            .exists()
    );
    backend
        .ingest_staged_publisher_source(&authorization, 1, &mut || Ok(()))
        .unwrap()
        .unwrap();
    assert_eq!(backend.manifest_count(), 1);
}

#[test]
fn publisher_source_reader_rechecks_buffered_reads_and_eof_with_sticky_failure() {
    let payload = b"buffered authority";
    let (_temp, backend, header, _) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let digest = backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    backend
        .stage_publisher_source_chunk(&publisher_chunk_request(&header, digest, 0, payload), now)
        .unwrap();
    let plan = single_file_plan(payload).unwrap();
    let path = backend
        .root_dir
        .join(PUBLISHER_SOURCE_DIR_V1)
        .join(hex::encode(header.order_id));
    for first_read in [2, payload.len()] {
        let allowed = std::cell::Cell::new(true);
        let mut authority = || {
            if allowed.get() {
                Ok(())
            } else {
                Err(publisher_source_rejected())
            }
        };
        let mut reader = PublisherSourceReaderV1 {
            path: &path,
            plan: &plan,
            index: 0,
            chunk: io::Cursor::new(Vec::new()),
            deadline: now + 900,
            current_authority: &mut authority,
            failed: false,
            damaged: false,
        };
        let mut buffer = vec![0; first_read];
        assert_eq!(reader.read(&mut buffer).unwrap(), first_read);
        assert_eq!(&buffer, &payload[..first_read]);
        allowed.set(false);
        assert!(reader.read(&mut [0; 1]).is_err());
        allowed.set(true);
        assert!(reader.read(&mut [0; 1]).is_err());
        assert!(reader.read(&mut []).is_err());
    }
}

#[test]
fn complete_publisher_source_publishes_all_chunks_once_and_survives_restart() {
    let payload = vec![0x5a; 1024 * 1024 + 1];
    let (_temp, backend, header, authorization) = publisher_source_fixture(&payload);
    let now = crate::unix_now_secs();
    let end = now + 900;
    let root = backend.root_dir.join(PUBLISHER_SOURCE_DIR_V1);
    let target = root.join(hex::encode(header.order_id));
    // A killed writer can leave an unpublished prefix. A restarted writer must not treat it
    // as a session, charge a second reservation, or reuse any of its bytes.
    let private = OwnerDirectory::open_or_create(&root)
        .unwrap()
        .create_child(PUBLISHER_SOURCE_PREPARATION_V1)
        .unwrap();
    private
        .write_private_atomic("chunk-00000000", b"incomplete", PublishMode::CreateNew)
        .unwrap();
    drop(private);
    let config = backend.config.clone();
    drop(backend);
    let backend = StorageBackend::new(config.clone()).unwrap();
    let calls = Cell::new(0);
    assert!(
        backend
            .stage_complete_publisher_source(
                &header,
                end,
                &mut &payload[..],
                || {
                    calls.set(calls.get() + 1);
                    assert_eq!(target.exists(), calls.get() == 3);
                    Ok(now)
                },
                || Ok(())
            )
            .unwrap()
    );
    assert_eq!(calls.get(), 3);
    assert!(!root.join(PUBLISHER_SOURCE_PREPARATION_V1).exists());
    assert_eq!(
        fs::read_dir(&target).unwrap().count(),
        header.chunks.len() + 1
    );
    for (i, chunk) in header.chunks.iter().enumerate() {
        let data = fs::read(target.join(format!("chunk-{i:08x}"))).unwrap();
        assert_eq!(blake3::hash(&data).as_bytes(), &chunk.digest);
    }
    assert_eq!(backend.manifest_count(), 0);
    drop(backend);
    let backend = StorageBackend::new(config).unwrap();
    assert_eq!(
        backend
            .publisher_source_progress(
                header.provider_id,
                header.order_id,
                authorization.manifest_digest(),
                1,
                end
            )
            .unwrap(),
        PublisherSourceProgressV1::Available
    );
    assert!(
        backend
            .ingest_staged_publisher_source(&authorization, 1, &mut || Ok(()))
            .unwrap()
            .is_some()
    );
    assert_eq!(backend.manifest_count(), 1);
}

#[test]
fn complete_publisher_source_refuses_corrupt_trailing_or_truncated_payloads() {
    let payload = vec![0x42; 1024 * 1024 + 1];
    let (_temp, backend, header, _) = publisher_source_fixture(&payload);
    let now = crate::unix_now_secs();
    let root = backend.root_dir.join(PUBLISHER_SOURCE_DIR_V1);
    let mut corrupt = payload.clone();
    corrupt[header.chunks[1].offset as usize] ^= 1;
    let mut trailing = payload.clone();
    trailing.push(0x13);
    for bad in [&corrupt[..], &trailing, &payload[..payload.len() - 1]] {
        let mut stream = bad;
        assert!(
            backend
                .stage_complete_publisher_source(
                    &header,
                    now + 900,
                    &mut stream,
                    || Ok(now),
                    || Ok(())
                )
                .is_err()
        );
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }
}

#[test]
fn complete_publisher_source_requires_live_authority_on_both_sides_of_publication() {
    let payload = b"retain original authorization until all effects finish";
    let (_temp, backend, header, _) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let root = backend.root_dir.join(PUBLISHER_SOURCE_DIR_V1);
    let target = root.join(hex::encode(header.order_id));
    for refusal in [2, 3] {
        let mut calls = 0;
        assert!(
            backend
                .stage_complete_publisher_source(
                    &header,
                    now + 900,
                    &mut &payload[..],
                    || {
                        calls += 1;
                        assert_eq!(target.exists(), calls == 3);
                        if calls == refusal {
                            return Err(publisher_source_rejected());
                        }
                        Ok(now)
                    },
                    || Ok(())
                )
                .is_err()
        );
        assert_eq!(calls, refusal);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }
    // The authenticated state read can take the caller past its original time bound.
    let calls = Cell::new(0);
    assert!(
        backend
            .stage_complete_publisher_source(
                &header,
                now + 900,
                &mut &payload[..],
                || {
                    calls.set(calls.get() + 1);
                    Ok(now)
                },
                || {
                    if calls.get() == 2 {
                        return Err(publisher_source_rejected());
                    }
                    Ok(())
                }
            )
            .is_err()
    );
    assert_eq!(calls.get(), 2);
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
}

#[test]
fn complete_publisher_source_leaves_an_existing_partial_session_untouched() {
    let payload = vec![0x44; 1024 * 1024 + 1];
    let (_temp, backend, header, authorization) = publisher_source_fixture(&payload);
    let now = crate::unix_now_secs();
    let end = now + 900;
    let original = backend.stage_publisher_source(&header, end, now).unwrap();
    backend
        .stage_publisher_source_chunk(
            &publisher_chunk_request(
                &header,
                original,
                0,
                &payload[..header.chunks[0].length as usize],
            ),
            now,
        )
        .unwrap();
    let dir = backend
        .root_dir
        .join(PUBLISHER_SOURCE_DIR_V1)
        .join(hex::encode(header.order_id));
    let file = dir.join("chunk-00000000");
    let identity = RetainedFile::open_regular(&file)
        .unwrap()
        .snapshot()
        .unwrap();
    assert!(
        !backend
            .stage_complete_publisher_source(&header, end, &mut io::empty(), || Ok(now), || Ok(()))
            .unwrap()
    );
    assert_eq!(
        identity,
        RetainedFile::open_regular(&file)
            .unwrap()
            .snapshot()
            .unwrap()
    );
    assert_eq!(
        backend
            .publisher_source_progress(
                header.provider_id,
                header.order_id,
                authorization.manifest_digest(),
                1,
                end
            )
            .unwrap(),
        PublisherSourceProgressV1::NeedsChunk(1)
    );
}

#[test]
fn complete_publisher_source_does_not_replace_a_destination_created_during_copy() {
    let payload = b"complete staged publisher bytes";
    let (_temp, backend, header, _) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let root = backend.root_dir.join(PUBLISHER_SOURCE_DIR_V1);
    let target = root.join(hex::encode(header.order_id));
    let mut calls = 0;
    let result = backend.stage_complete_publisher_source(
        &header,
        now + 900,
        &mut &payload[..],
        || {
            calls += 1;
            if calls == 2 {
                let directory =
                    OwnerDirectory::open(&root)?.create_child(hex::encode(header.order_id))?;
                directory.write_private_atomic(
                    "existing",
                    b"other session",
                    PublishMode::CreateNew,
                )?;
            }
            Ok(now)
        },
        || Ok(()),
    );
    assert!(result.is_err());
    assert_eq!(fs::read(target.join("existing")).unwrap(), b"other session");
    assert!(!target.join(PUBLISHER_SOURCE_METADATA_V1).exists());
}

#[test]
fn complete_publisher_source_charges_header_and_payload_against_staging_quotas() {
    let payload = b"publisher staging reservation";
    let (temp, backend, header, _) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let reset = |name, capacity, pins| {
        StorageBackend::new(
            StorageConfig::builder()
                .enabled(true)
                .data_dir(canonical_temp_path(&temp).join(name))
                .provider_id(backend.config.provider_id())
                .max_pins(pins)
                .max_capacity_bytes(iroha_config::base::util::Bytes(capacity))
                .build(),
        )
        .unwrap()
    };
    let disabled = reset("disabled", 1 << 20, 0);
    assert!(matches!(
        disabled.stage_complete_publisher_source(
            &header,
            now + 900,
            &mut &payload[..],
            || Ok(now),
            || Ok(())
        ),
        Err(StorageError::PinLimitReached { limit: 0 })
    ));
    assert!(matches!(
        disabled.stage_publisher_source(&header, now + 900, now),
        Err(StorageError::PinLimitReached { limit: 0 })
    ));
    let capped = reset("capacity", payload.len() as u64, 4);
    assert!(matches!(
        capped.stage_complete_publisher_source(
            &header,
            now + 900,
            &mut &payload[..],
            || Ok(now),
            || Ok(())
        ),
        Err(StorageError::CapacityExceeded { .. })
    ));
    let one = reset("pins", 1 << 20, 1);
    one.stage_publisher_source(&header, now + 900, now).unwrap();
    let other = PublisherSourceHeaderV1 {
        order_id: [0x84; 32],
        ..header
    };
    assert!(matches!(
        one.stage_complete_publisher_source(
            &other,
            now + 900,
            &mut &payload[..],
            || Ok(now),
            || Ok(())
        ),
        Err(StorageError::PinLimitReached { .. })
    ));
}

fn staged_session(backend: &StorageBackend, header: &PublisherSourceHeaderV1) -> PathBuf {
    backend
        .root_dir
        .join(PUBLISHER_SOURCE_DIR_V1)
        .join(hex::encode(header.order_id))
}

#[cfg(unix)]
#[test]
fn a_staged_chunk_touched_during_its_ingest_is_read_again() {
    let _serial = CHUNK_READ_TEST_SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let payload = b"a backup agent may touch a staged chunk while it is read";
    let (_temp, backend, header, authorization) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let digest = backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    backend
        .stage_publisher_source_chunk(&publisher_chunk_request(&header, digest, 0, payload), now)
        .unwrap();
    let chunk = staged_session(&backend, &header).join("chunk-00000000");
    let (entered, reading) = mpsc::channel();
    let (release, released) = mpsc::channel();
    *CHUNK_READ_TEST_HOOK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ChunkReadTestHook {
        path: chunk.clone(),
        entered,
        release: released,
    });
    let node = &backend;
    let ingested = thread::scope(|scope| {
        let ingest = scope
            .spawn(move || node.ingest_staged_publisher_source(&authorization, 1, &mut || Ok(())));
        reading
            .recv_timeout(Duration::from_secs(30))
            .expect("the ingest opened the chunk");
        fs::File::options()
            .write(true)
            .open(&chunk)
            .and_then(|file| file.set_modified(UNIX_EPOCH))
            .expect("touch the chunk");
        release.send(()).expect("release the read");
        ingest.join().unwrap().unwrap()
    });
    let stored = ingested.expect("an intact upload is never discarded");
    assert_eq!(
        backend
            .read_payload_range(&stored, 0, payload.len())
            .unwrap(),
        payload
    );
}

#[test]
fn a_callers_spent_decode_budget_never_discards_a_session() {
    let payload = b"another publisher's complete upload";
    let (_temp, backend, header, _) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    let config = backend.config.clone();
    drop(backend);
    // A restarted store has no cached copy, so it must decode the header again.
    let backend = StorageBackend::new(config).unwrap();
    backend
        .publisher_sources
        .lock()
        .unwrap()
        .remove(&header.order_id);
    let session = staged_session(&backend, &header);
    let spent = norito::DecodeLimits::new(1 << 20, 1 << 20, 0, 0, 64);
    let refused =
        norito::with_decode_limits_scope(spent, || backend.reclaim_expired_publisher_sources(now));
    assert!(refused.is_err());
    assert!(session.is_dir());
    // The same sweep outside that scope reads the healthy header and keeps it too.
    backend.reclaim_expired_publisher_sources(now).unwrap();
    assert!(session.is_dir());
}

#[test]
fn a_full_disk_refuses_staging_and_ingest_but_keeps_the_upload() {
    let payload = b"space is needed twice until the ingest ends";
    let (_temp, backend, header, authorization) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let session = staged_session(&backend, &header);
    let free = |bytes: Option<u64>| *backend.free_space.lock().unwrap() = bytes;
    let refused = |result: Result<(), StorageError>| {
        assert!(
            matches!(result, Err(StorageError::DiskSpaceExhausted { .. })),
            "{result:?}"
        );
    };
    let bytes = payload.len() as u64;

    // Room for one copy is not enough to start.
    free(Some(CONTROL_WRITE_HEADROOM_BYTES + bytes));
    refused(
        backend
            .stage_publisher_source(&header, now + 900, now)
            .map(drop),
    );
    refused(
        backend
            .stage_complete_publisher_source(
                &header,
                now + 900,
                &mut &payload[..],
                || Ok(now),
                || Ok(()),
            )
            .map(drop),
    );
    assert!(!session.exists());

    free(None);
    let digest = backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    let upload = publisher_chunk_request(&header, digest, 0, payload);
    free(Some(CONTROL_WRITE_HEADROOM_BYTES + bytes - 1));
    refused(backend.stage_publisher_source_chunk(&upload, now));
    free(Some(CONTROL_WRITE_HEADROOM_BYTES + bytes));
    backend.stage_publisher_source_chunk(&upload, now).unwrap();

    free(Some(CONTROL_WRITE_HEADROOM_BYTES + bytes - 1));
    refused(
        backend
            .ingest_staged_publisher_source(&authorization, 1, &mut || Ok(()))
            .map(drop),
    );
    assert!(session.join("chunk-00000000").is_file());
    assert_eq!(
        backend.available_capacity(),
        backend.config.max_capacity_bytes().0,
        "a refused ingest returns its reservation"
    );
    free(None);
    assert!(
        backend
            .ingest_staged_publisher_source(&authorization, 1, &mut || Ok(()))
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_header_lost_during_its_ingest_does_not_stop_other_publishers() {
    let payload = b"only the affected assignment starts over";
    let (_temp, backend, header, authorization) = publisher_source_fixture(payload);
    let now = crate::unix_now_secs();
    let digest = backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    backend
        .stage_publisher_source_chunk(&publisher_chunk_request(&header, digest, 0, payload), now)
        .unwrap();
    let session = staged_session(&backend, &header);
    let other = PublisherSourceHeaderV1 {
        order_id: [0x77; 32],
        ..header.clone()
    };
    let mut calls = 0;
    let result = backend.ingest_staged_publisher_source(&authorization, 1, &mut || {
        calls += 1;
        if calls == 2 {
            fs::write(session.join(PUBLISHER_SOURCE_METADATA_V1), b"not Norito").unwrap();
            backend
                .stage_publisher_source(&other, now + 900, now)
                .expect("another publisher continues");
            backend.reclaim_expired_publisher_sources(now).unwrap();
            assert!(session.is_dir(), "the ingest still reads this session");
        }
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(backend.manifest_count(), 0);
    assert!(
        backend
            .publisher_sources
            .lock()
            .unwrap()
            .ingesting
            .is_empty()
    );
    // Its publisher replaces the damaged session at once.
    backend
        .stage_publisher_source(&header, now + 900, now)
        .unwrap();
    assert!(!session.join("chunk-00000000").exists());
}

#[test]
fn a_restart_reclaims_expired_uploads() {
    let (_temp, backend, header, _) = publisher_source_fixture(b"left behind by a stopped node");
    let now = crate::unix_now_secs();
    backend
        .stage_publisher_source(&header, now + 1, now)
        .unwrap();
    let live = PublisherSourceHeaderV1 {
        order_id: [0x77; 32],
        ..header.clone()
    };
    backend
        .stage_publisher_source(&live, now + 900, now)
        .unwrap();
    let config = backend.config.clone();
    drop(backend);
    while crate::unix_now_secs() <= now + 1 {
        thread::sleep(Duration::from_millis(50));
    }
    let backend = StorageBackend::new(config).unwrap();
    assert!(!staged_session(&backend, &header).exists());
    assert!(staged_session(&backend, &live).is_dir());
}
