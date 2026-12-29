#[test]
fn snapshot_reader_enforces_exact_byte_boundary() {
    const TEST_LIMIT: usize = 64;
    let dir = tempdir().expect("create temp dir");
    let path = dir.path().join("snapshot.norito");
    let exact = vec![0xA5; TEST_LIMIT];
    fs::write(&path, &exact).expect("write exact-boundary fixture");

    let bytes = read_snapshot_bytes_with_limit(&path, TEST_LIMIT)
        .expect("read exact-boundary snapshot")
        .expect("snapshot exists");
    assert_eq!(bytes, exact);

    fs::write(&path, vec![0x5A; TEST_LIMIT + 1]).expect("write oversized fixture");
    let err = read_snapshot_bytes_with_limit(&path, TEST_LIMIT)
        .expect_err("max plus one must be rejected");
    assert!(matches!(
        err,
        StreamingSnapshotError::ResourceLimitExceeded {
            resource: "ciphertext bytes",
            observed: 65,
            limit: 64,
        }
    ));
}

#[cfg(unix)]
#[test]
fn snapshot_reader_rejects_symlink() {
    use std::os::unix::fs::symlink;

    let dir = tempdir().expect("create temp dir");
    let target = dir.path().join("target.norito");
    let link = dir.path().join("snapshot.norito");
    fs::write(&target, [0x11; 8]).expect("write target");
    symlink(&target, &link).expect("create symlink");

    let err =
        read_snapshot_bytes_with_limit(&link, 64).expect_err("snapshot symlinks must be rejected");
    assert!(matches!(
        err,
        StreamingSnapshotError::Io(ref source)
            if source.kind() == io::ErrorKind::InvalidData
    ));
}

fn sample_snapshot_entry(port: u16) -> StreamingSnapshotEntry {
    let key_pair = checked_random_keypair();
    let peer = make_peer(&key_pair, port);
    StreamingSnapshotEntry {
        role: CapabilityRole::Viewer,
        peer: peer.id().clone(),
        snapshot: StreamingSessionSnapshot {
            role: CapabilityRole::Viewer,
            session_id: hash_with(0x91),
            key_counter: 1,
            suite: EncryptionSuite::X25519ChaCha20Poly1305(hash_with(0x92)),
            kem_suite_id: 1,
            sts_root: hash_with(0x93),
            latest_gck: None,
            last_content_key_id: None,
            last_content_key_valid_from: None,
            cadence: None,
            transport_capabilities: None,
            negotiated_capabilities: None,
            kyber_remote_public: None,
            kyber_remote_fingerprint: None,
            kyber_local_public: None,
            kyber_local_fingerprint: None,
        },
    }
}

#[test]
fn snapshot_file_bounds_reject_entry_count_and_variable_blobs() {
    let entry = sample_snapshot_entry(16_101);
    let oversized_entries = StreamingSnapshotFile {
        version: SNAPSHOT_VERSION,
        entries: vec![entry.clone(); SNAPSHOT_MAX_ENTRIES_V1 + 1],
    };
    let err = validate_snapshot_file_bounds(&oversized_entries)
        .expect_err("entry max plus one must be rejected");
    assert!(matches!(
        err,
        StreamingSnapshotError::ResourceLimitExceeded {
            resource: "entries",
            observed,
            limit,
        } if observed == (SNAPSHOT_MAX_ENTRIES_V1 + 1) as u64
            && limit == SNAPSHOT_MAX_ENTRIES_V1 as u64
    ));

    let mut oversized_key = entry;
    oversized_key.snapshot.kyber_remote_public =
        Some(vec![0x44; SNAPSHOT_MAX_KEM_PUBLIC_KEY_BYTES_V1 + 1]);
    let err = validate_snapshot_file_bounds(&StreamingSnapshotFile {
        version: SNAPSHOT_VERSION,
        entries: vec![oversized_key],
    })
    .expect_err("ML-KEM max plus one must be rejected");
    assert!(matches!(
        err,
        StreamingSnapshotError::ResourceLimitExceeded {
            resource: "remote ML-KEM public key bytes",
            observed,
            limit,
        } if observed == (SNAPSHOT_MAX_KEM_PUBLIC_KEY_BYTES_V1 + 1) as u64
            && limit == SNAPSHOT_MAX_KEM_PUBLIC_KEY_BYTES_V1 as u64
    ));
}

#[test]
fn snapshot_load_falls_back_from_corrupt_temp_without_buffering_both_candidates() {
    let dir = tempdir().expect("create temp dir");
    let path = dir.path().join("sessions.norito");
    let tmp_path = snapshot_temp_path(&path);
    let material = StreamingKeyMaterial::new(checked_random_ed25519_keypair())
        .expect("streaming key material");
    let key = snapshot_session_key(&material);
    let encryptor = SymmetricEncryptor::<ChaCha20Poly1305>::new_from_session_key(&key)
        .expect("snapshot encryptor");
    let plaintext = norito_core::to_bytes(&StreamingSnapshotFile {
        version: SNAPSHOT_VERSION,
        entries: Vec::new(),
    })
    .expect("encode empty snapshot");
    let main_bytes = encryptor
        .encrypt_easy(SNAPSHOT_AAD, plaintext.as_slice())
        .expect("encrypt main snapshot");
    fs::write(&path, &main_bytes).expect("write main snapshot");
    fs::write(&tmp_path, [0xFF; 8]).expect("write corrupt temp snapshot");

    let handle = StreamingHandle::new()
        .with_snapshot_encryption_key(&key)
        .expect("configure snapshot encryption key");
    handle
        .load_snapshots_from_path(&path)
        .expect("valid main snapshot must survive a corrupt temp candidate");
    assert_eq!(fs::read(&path).expect("read main snapshot"), main_bytes);
    assert!(tmp_path.exists(), "corrupt temp candidate is not promoted");
}
