#[test]
fn committed_projection_canonical_validation_rejects_reordering_and_overflow() {
    let trust = trust_policy();
    let policy = publication_policy(&trust);
    let policy_digest = policy.digest().expect("publication policy digest");
    let signed = signed_snapshot(&trust, [0xE2; 16], None, FINALIZED_AT_MS / 1_000);
    let material_digest = [0xE3; 32];
    let signed_result_digest = signed_result_digest(&signed).expect("signed digest");
    let (acknowledgement, governance_readback) =
        governance_readback(&policy, 1, material_digest, signed_result_digest, &signed);
    let committed = ReputationCommittedSnapshotV1 {
        sequence: 1,
        material_digest,
        signed_result_digest,
        signed_result: signed.clone(),
        governance_acknowledgement: acknowledgement,
    };
    let mut checkpoint = ReputationPublicationCheckpointV1::empty(policy_digest);
    checkpoint
        .commit_authoritative(
            committed.clone(),
            &policy,
            &trust,
            governance_readback.clone(),
        )
        .expect("commit projection");
    checkpoint
        .committed_read
        .validate(policy_digest)
        .expect("validate projection");
    checkpoint
        .commit_authoritative(committed, &policy, &trust, governance_readback.clone())
        .expect("exact replay");
    assert_eq!(checkpoint.committed_read.events.len(), 1);
    assert_eq!(checkpoint.committed_snapshots.len(), 1);
    let projection = checkpoint.committed_read.clone();

    let canonical = norito::to_bytes(&checkpoint).expect("canonical checkpoint");
    assert_eq!(
        decode_publication_checkpoint(&canonical, &policy, policy_digest, &trust)
            .expect("decode canonical checkpoint"),
        checkpoint
    );
    let mut noncanonical = canonical;
    noncanonical.push(0);
    assert!(matches!(
        decode_publication_checkpoint(&noncanonical, &policy, policy_digest, &trust),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));

    let mut reordered = projection.clone();
    reordered.events.push(reordered.events[0].clone());
    assert!(matches!(
        reordered.validate(policy_digest),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));

    let mut oversized = projection;
    oversized.events =
        vec![oversized.events[0].clone(); REPUTATION_COMMITTED_READ_MAX_EVENTS_V1 + 1];
    assert!(matches!(
        oversized.validate(policy_digest),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));
}

#[test]
fn committed_snapshot_history_is_bounded_ordered_and_restart_safe() {
    let trust = trust_policy();
    let policy = publication_policy(&trust);
    let policy_digest = policy.digest().expect("publication policy digest");
    let mut checkpoint = ReputationPublicationCheckpointV1::empty(policy_digest);
    let mut previous_snapshot_id = None;
    let mut previous_governance_readback = None;

    for offset in 0_u8..3 {
        let snapshot_id = [0xC0 + offset; 16];
        let signed = signed_snapshot(
            &trust,
            snapshot_id,
            previous_snapshot_id,
            FINALIZED_AT_MS / 1_000 + u64::from(offset),
        );
        let material_digest = [0xD0 + offset; 32];
        let signed_result_digest = signed_result_digest(&signed).expect("signed result digest");
        let sequence = u64::from(offset) + 1;
        let (acknowledgement, governance_readback) = governance_readback_after(
            &policy,
            sequence,
            material_digest,
            signed_result_digest,
            &signed,
            previous_governance_readback.as_ref(),
        );
        let current_governance_readback = governance_readback
            .reconstruct_readback(&signed)
            .expect("reconstruct Governance DAG readback");
        let committed = ReputationCommittedSnapshotV1 {
            sequence,
            material_digest,
            signed_result_digest,
            signed_result: signed,
            governance_acknowledgement: acknowledgement,
        };
        checkpoint
            .commit_authoritative_with_retention_limit(
                committed,
                &policy,
                &trust,
                governance_readback,
                2,
            )
            .expect("commit bounded authoritative snapshot");
        previous_snapshot_id = Some(snapshot_id);
        previous_governance_readback = Some(current_governance_readback);
    }

    assert_eq!(checkpoint.committed_snapshots.len(), 2);
    assert_eq!(checkpoint.committed_governance_readbacks.len(), 2);
    assert_eq!(
        checkpoint
            .committed_snapshots
            .iter()
            .map(|committed| committed.signed_result.snapshot.snapshot_id)
            .collect::<Vec<_>>(),
        vec![[0xC1; 16], [0xC2; 16]]
    );
    assert_eq!(
        checkpoint
            .committed_read
            .events
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(
        checkpoint
            .committed_read
            .latest
            .as_ref()
            .map(|committed| committed.signed_result.snapshot.snapshot_id),
        Some([0xC2; 16])
    );
    assert!(
        checkpoint
            .committed_snapshots
            .iter()
            .all(|committed| committed.signed_result.snapshot.snapshot_id != [0xC0; 16]),
        "the oldest identifier must be unavailable after bounded eviction"
    );
    validate_publication_checkpoint(&checkpoint, &policy, policy_digest, &trust)
        .expect("validate bounded history");

    let mut expected_byte_bounded = checkpoint.clone();
    assert!(expected_byte_bounded.evict_oldest_committed());
    let expected_byte_bounded_bytes =
        norito::to_bytes(&expected_byte_bounded).expect("encode one retained snapshot");
    let byte_ceiling =
        u64::try_from(expected_byte_bounded_bytes.len()).expect("fixture length fits u64");
    let (byte_bounded, byte_bounded_bytes) = encode_bounded_publication_checkpoint(
        checkpoint.clone(),
        &policy,
        policy_digest,
        &trust,
        byte_ceiling,
    )
    .expect("evict the oldest snapshot to meet the byte ceiling");
    assert_eq!(byte_bounded, expected_byte_bounded);
    assert_eq!(byte_bounded_bytes, expected_byte_bounded_bytes);
    assert_eq!(
        decode_publication_checkpoint(&byte_bounded_bytes, &policy, policy_digest, &trust,)
            .expect("restore byte-bounded history"),
        expected_byte_bounded
    );
    assert!(matches!(
        encode_bounded_publication_checkpoint(
            checkpoint.clone(),
            &policy,
            policy_digest,
            &trust,
            byte_ceiling - 1,
        ),
        Err(ReputationRuntimeError::CheckpointTooLarge)
    ));

    let canonical = norito::to_bytes(&checkpoint).expect("encode bounded history");
    assert_eq!(
        decode_publication_checkpoint(&canonical, &policy, policy_digest, &trust)
            .expect("restore bounded history"),
        checkpoint
    );
}

#[test]
fn canonical_checkpoint_rejects_forged_snapshot_signature() {
    let trust = trust_policy();
    let policy = publication_policy(&trust);
    let policy_digest = policy.digest().expect("publication policy digest");
    let signed = signed_snapshot(&trust, [0xE4; 16], None, FINALIZED_AT_MS / 1_000);
    let mut checkpoint = ReputationPublicationCheckpointV1 {
        version: REPUTATION_PUBLICATION_CHECKPOINT_VERSION_V1,
        policy_digest,
        pending: Some(StoredReputationPublicationV1 {
            sequence: 1,
            material_digest: [0xE5; 32],
            signed_result_digest: signed_result_digest(&signed).expect("signed digest"),
            signed_result: signed,
            governance_acknowledgement: None,
            governance_readback: None,
        }),
        committed_read: ReputationCommittedReadProjectionV1::empty(policy_digest),
        committed_snapshots: Vec::new(),
        committed_governance_readbacks: Vec::new(),
    };
    let canonical = norito::to_bytes(&checkpoint).expect("canonical valid checkpoint");
    decode_publication_checkpoint(&canonical, &policy, policy_digest, &trust)
        .expect("valid pending checkpoint");

    let mut untrusted_signer = checkpoint.clone();
    let untrusted_pending = untrusted_signer
        .pending
        .as_mut()
        .expect("pending publication");
    untrusted_pending.signed_result.signatures[0].signer_id = "threshold-z".to_owned();
    untrusted_pending.signed_result_digest =
        signed_result_digest(&untrusted_pending.signed_result)
            .expect("untrusted structural digest");
    let untrusted_signer =
        norito::to_bytes(&untrusted_signer).expect("canonical untrusted-signer checkpoint");
    assert!(matches!(
        decode_publication_checkpoint(&untrusted_signer, &policy, policy_digest, &trust),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));

    let pending = checkpoint.pending.as_mut().expect("pending publication");
    let signing_digest = pending
        .signed_result
        .signing_digest()
        .expect("snapshot signing digest");
    pending.signed_result.signatures[0].signature = SigningKey::from_bytes(&[0x72; 32])
        .sign(&signing_digest)
        .to_bytes();
    pending.signed_result_digest =
        signed_result_digest(&pending.signed_result).expect("forged structural digest");
    let forged = norito::to_bytes(&checkpoint).expect("canonical forged checkpoint");
    assert!(matches!(
        decode_publication_checkpoint(&forged, &policy, policy_digest, &trust),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));
}

#[test]
fn signed_head_inclusion_path_is_persisted_and_reverified_on_restart() {
    let trust = trust_policy();
    let policy = publication_policy(&trust);
    let policy_digest = policy.digest().expect("publication policy digest");
    let before = signed_snapshot(&trust, [0x31; 16], None, FINALIZED_AT_MS / 1_000);
    let target = signed_snapshot(&trust, [0x32; 16], None, FINALIZED_AT_MS / 1_000 + 1);
    let after = signed_snapshot(&trust, [0x33; 16], None, FINALIZED_AT_MS / 1_000 + 2);
    let first = governance_block_after(&before, None);
    let target_block = governance_block_after(&target, Some(&first));
    let tip = governance_block_after(&after, Some(&target_block));
    let readback = ReputationGovernanceDagReadbackV1 {
        version: REPUTATION_GOVERNANCE_DAG_READBACK_VERSION_V1,
        head: governance_head(&[first.clone(), target_block.clone(), tip.clone()]),
        inclusion_path: vec![first, target_block, tip],
    };
    let material_digest = [0x34; 32];
    let target_digest = signed_result_digest(&target).expect("signed result digest");
    let (acknowledgement, target_index) = governance_acknowledgement_from_readback(
        &policy,
        1,
        material_digest,
        target_digest,
        &target,
        &readback,
        None,
    )
    .expect("validate signed-head inclusion");
    assert_eq!(target_index, 1);
    let mut substituted_head = readback.clone();
    substituted_head.head.publisher_peer_id = b"peer-b".to_vec();
    substituted_head.head.head_signature = empty_governance_signature();
    let substituted_payload = substituted_head
        .head
        .signature_payload_bytes()
        .expect("encode substituted head payload");
    let governance_signing_key = SigningKey::from_bytes(&[0xB1; 32]);
    substituted_head.head.head_signature = GovernanceLogSignatureV1 {
        algorithm: GovernanceSignatureAlgorithm::Ed25519,
        public_key: governance_signing_key.verifying_key().to_bytes().to_vec(),
        signature: governance_signing_key
            .sign(&substituted_payload)
            .to_bytes()
            .to_vec(),
    };
    substituted_head
        .head
        .validate()
        .expect("substituted head remains cryptographically valid");
    assert!(matches!(
        governance_acknowledgement_from_readback(
            &policy,
            1,
            material_digest,
            target_digest,
            &target,
            &substituted_head,
            None,
        ),
        Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement)
    ));
    let stored =
        StoredReputationGovernanceDagReadbackV1::from_readback(&readback, target_index)
            .expect("compact readback");
    let committed = ReputationCommittedSnapshotV1 {
        sequence: 1,
        material_digest,
        signed_result_digest: target_digest,
        signed_result: target,
        governance_acknowledgement: acknowledgement,
    };
    let mut checkpoint = ReputationPublicationCheckpointV1::empty(policy_digest);
    checkpoint
        .commit_authoritative(committed, &policy, &trust, stored)
        .expect("commit signed-head inclusion");

    let canonical = norito::to_bytes(&checkpoint).expect("encode checkpoint");
    assert_eq!(
        decode_publication_checkpoint(&canonical, &policy, policy_digest, &trust)
            .expect("restart must reverify the full retained path"),
        checkpoint
    );

    let mut forged_path = checkpoint.clone();
    forged_path.committed_governance_readbacks[0].path_after_target[0]
        .block_signature
        .signature[0] ^= 0x01;
    let forged_path = norito::to_bytes(&forged_path).expect("encode forged path checkpoint");
    assert!(matches!(
        decode_publication_checkpoint(&forged_path, &policy, policy_digest, &trust),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));

    let mut forged_head = checkpoint;
    forged_head.committed_governance_readbacks[0]
        .head
        .head_signature
        .signature[0] ^= 0x01;
    let forged_head = norito::to_bytes(&forged_head).expect("encode forged head checkpoint");
    assert!(matches!(
        decode_publication_checkpoint(&forged_head, &policy, policy_digest, &trust),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));
}

#[test]
fn governance_readback_rejects_oversize_path_without_truncation() {
    let trust = trust_policy();
    let policy = publication_policy(&trust);
    let signed = signed_snapshot(&trust, [0x41; 16], None, FINALIZED_AT_MS / 1_000);
    let mut path = Vec::new();
    for _ in 0..=REPUTATION_GOVERNANCE_DAG_MAX_INCLUSION_BLOCKS_V1 {
        let block = governance_block_after(&signed, path.last());
        path.push(block);
    }
    let readback = ReputationGovernanceDagReadbackV1 {
        version: REPUTATION_GOVERNANCE_DAG_READBACK_VERSION_V1,
        head: governance_head(&path),
        inclusion_path: path,
    };
    let error = governance_acknowledgement_from_readback(
        &policy,
        1,
        [0x42; 32],
        signed_result_digest(&signed).expect("signed result digest"),
        &signed,
        &readback,
        None,
    )
    .expect_err("oversize inclusion path must fail closed");
    assert_eq!(
        error,
        ReputationRuntimeError::GovernanceReadbackPathTooLong {
            found: REPUTATION_GOVERNANCE_DAG_MAX_INCLUSION_BLOCKS_V1 + 1,
            maximum: REPUTATION_GOVERNANCE_DAG_MAX_INCLUSION_BLOCKS_V1,
        }
    );
}

#[test]
fn governance_readback_requires_the_exact_target_once() {
    let trust = trust_policy();
    let policy = publication_policy(&trust);
    let target = signed_snapshot(&trust, [0x45; 16], None, FINALIZED_AT_MS / 1_000);
    let other = signed_snapshot(&trust, [0x46; 16], None, FINALIZED_AT_MS / 1_000);
    let other_block = governance_block_after(&other, None);
    let missing = ReputationGovernanceDagReadbackV1 {
        version: REPUTATION_GOVERNANCE_DAG_READBACK_VERSION_V1,
        head: governance_head(std::slice::from_ref(&other_block)),
        inclusion_path: vec![other_block],
    };
    assert!(matches!(
        governance_acknowledgement_from_readback(
            &policy,
            1,
            [0x47; 32],
            signed_result_digest(&target).expect("target digest"),
            &target,
            &missing,
            None,
        ),
        Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement)
    ));

    let first_target = governance_block_after(&target, None);
    let wrong_version = ReputationGovernanceDagReadbackV1 {
        version: 0,
        head: governance_head(std::slice::from_ref(&first_target)),
        inclusion_path: vec![first_target.clone()],
    };
    assert!(matches!(
        governance_acknowledgement_from_readback(
            &policy,
            1,
            [0x48; 32],
            signed_result_digest(&target).expect("target digest"),
            &target,
            &wrong_version,
            None,
        ),
        Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement)
    ));

    let second_target = governance_block_after(&target, Some(&first_target));
    let duplicate = ReputationGovernanceDagReadbackV1 {
        version: REPUTATION_GOVERNANCE_DAG_READBACK_VERSION_V1,
        head: governance_head(&[first_target.clone(), second_target.clone()]),
        inclusion_path: vec![first_target, second_target],
    };
    assert!(matches!(
        governance_acknowledgement_from_readback(
            &policy,
            1,
            [0x49; 32],
            signed_result_digest(&target).expect("target digest"),
            &target,
            &duplicate,
            None,
        ),
        Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement)
    ));
}

#[test]
fn governance_readback_rejects_fork_and_rollback_from_previous_head() {
    let trust = trust_policy();
    let policy = publication_policy(&trust);
    let previous = signed_snapshot(&trust, [0x51; 16], None, FINALIZED_AT_MS / 1_000);
    let previous_block = governance_block_after(&previous, None);
    let previous_readback = ReputationGovernanceDagReadbackV1 {
        version: REPUTATION_GOVERNANCE_DAG_READBACK_VERSION_V1,
        head: governance_head(std::slice::from_ref(&previous_block)),
        inclusion_path: vec![previous_block],
    };
    governance_acknowledgement_from_readback(
        &policy,
        1,
        [0x52; 32],
        signed_result_digest(&previous).expect("previous digest"),
        &previous,
        &previous_readback,
        None,
    )
    .expect("validate previous authenticated head");

    let target = signed_snapshot(
        &trust,
        [0x53; 16],
        Some(previous.snapshot.snapshot_id),
        FINALIZED_AT_MS / 1_000 + 1,
    );
    let fork_root = governance_block_after(
        &signed_snapshot(&trust, [0x54; 16], None, FINALIZED_AT_MS / 1_000),
        None,
    );
    let fork_target = governance_block_after(&target, Some(&fork_root));
    let fork_readback = ReputationGovernanceDagReadbackV1 {
        version: REPUTATION_GOVERNANCE_DAG_READBACK_VERSION_V1,
        head: governance_head(std::slice::from_ref(&fork_target)),
        inclusion_path: vec![fork_target],
    };
    assert!(matches!(
        governance_acknowledgement_from_readback(
            &policy,
            2,
            [0x55; 32],
            signed_result_digest(&target).expect("target digest"),
            &target,
            &fork_readback,
            Some(&previous_readback),
        ),
        Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement)
    ));

    let rollback_block = governance_block_after(&target, None);
    let rollback_readback = ReputationGovernanceDagReadbackV1 {
        version: REPUTATION_GOVERNANCE_DAG_READBACK_VERSION_V1,
        head: governance_head(std::slice::from_ref(&rollback_block)),
        inclusion_path: vec![rollback_block],
    };
    assert!(matches!(
        governance_acknowledgement_from_readback(
            &policy,
            2,
            [0x56; 32],
            signed_result_digest(&target).expect("target digest"),
            &target,
            &rollback_readback,
            Some(&previous_readback),
        ),
        Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement)
    ));
}

#[test]
fn canonical_checkpoint_rejects_forged_governance_readback_signature() {
    let trust = trust_policy();
    let policy = publication_policy(&trust);
    let policy_digest = policy.digest().expect("publication policy digest");
    let signed = signed_snapshot(&trust, [0xE6; 16], None, FINALIZED_AT_MS / 1_000);
    let material_digest = [0xE7; 32];
    let signed_result_digest = signed_result_digest(&signed).expect("signed digest");
    let (acknowledgement, governance_readback) =
        governance_readback(&policy, 1, material_digest, signed_result_digest, &signed);
    let committed = ReputationCommittedSnapshotV1 {
        sequence: 1,
        material_digest,
        signed_result_digest,
        signed_result: signed,
        governance_acknowledgement: acknowledgement,
    };
    let mut checkpoint = ReputationPublicationCheckpointV1::empty(policy_digest);
    checkpoint
        .commit_authoritative(committed, &policy, &trust, governance_readback)
        .expect("commit valid projection");
    let canonical = norito::to_bytes(&checkpoint).expect("canonical valid checkpoint");
    decode_publication_checkpoint(&canonical, &policy, policy_digest, &trust)
        .expect("valid committed checkpoint");

    let mut forged_acknowledgement = checkpoint.clone();
    forged_acknowledgement
        .committed_read
        .latest
        .as_mut()
        .expect("committed snapshot")
        .governance_acknowledgement
        .dag_block_cid[0] ^= 0x01;
    let forged_acknowledgement =
        norito::to_bytes(&forged_acknowledgement).expect("canonical forged acknowledgement");
    assert!(matches!(
        decode_publication_checkpoint(&forged_acknowledgement, &policy, policy_digest, &trust),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));

    checkpoint
        .committed_governance_readbacks
        .last_mut()
        .expect("committed Governance DAG readback")
        .target
        .block_signature
        .signature[0] ^= 0x01;
    let forged = norito::to_bytes(&checkpoint).expect("canonical forged DAG checkpoint");
    assert!(matches!(
        decode_publication_checkpoint(&forged, &policy, policy_digest, &trust),
        Err(ReputationRuntimeError::InvalidCheckpoint)
    ));
}

#[test]
fn malformed_ack_and_noncanonical_checkpoint_fail_closed() {
    let mut acknowledgement = ReputationGovernanceDagAcknowledgementV1 {
        version: REPUTATION_GOVERNANCE_DAG_ACKNOWLEDGEMENT_VERSION_V1,
        sequence: 1,
        material_digest: [1; 32],
        signed_result_digest: [2; 32],
        dag_block_sequence: 0,
        dag_block_cid: [3; 32],
        dag_node_cid: [4; 32],
        published_at_unix: 1,
        publisher_key_digest: [5; 32],
    };
    acknowledgement.dag_block_cid = [0; 32];
    assert!(matches!(
        acknowledgement.validate(),
        Err(ReputationRuntimeError::InvalidGovernanceAcknowledgement)
    ));

    let temp = TempDir::new().expect("tempdir");
    fs::write(
        temp.path()
            .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1),
        [0xFF, 0x00, 0x01],
    )
    .expect("write corrupt checkpoint");
    assert!(matches!(
        ReputationJournalProducerOutboxV1::open(temp.path(), producer_policy()),
        Err(ReputationRuntimeError::InvalidCheckpoint)
            | Err(ReputationRuntimeError::CheckpointIo)
    ));
}

#[test]
fn operation_keys_bind_phase_material_and_signed_result() {
    let signing = publication_idempotency_key(
        b"sorafs-reputation-threshold-signing-operation-v1",
        1,
        [0xC1; 32],
        None,
    )
    .expect("signing key");
    let governance = publication_idempotency_key(
        b"sorafs-reputation-governance-publication-operation-v1",
        1,
        [0xC1; 32],
        Some([0xC2; 32]),
    )
    .expect("governance key");
    let substituted = publication_idempotency_key(
        b"sorafs-reputation-governance-publication-operation-v1",
        1,
        [0xC1; 32],
        Some([0xC3; 32]),
    )
    .expect("substituted key");
    assert_ne!(signing, governance);
    assert_ne!(governance, substituted);
}

#[test]
fn governance_publisher_key_rejects_weak_and_noncanonical_points() {
    let mut weak_identity = [0_u8; 32];
    weak_identity[0] = 1;
    assert!(!valid_ed25519_verifying_key(weak_identity));
    assert!(!valid_ed25519_verifying_key([0xFF; 32]));
    assert!(valid_ed25519_verifying_key(
        SigningKey::from_bytes(&[0xD1; 32])
            .verifying_key()
            .to_bytes()
    ));
}
