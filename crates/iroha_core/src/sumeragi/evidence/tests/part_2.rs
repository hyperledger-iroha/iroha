#[test]
#[allow(clippy::too_many_lines)]
fn double_vote_recording_formal_gate_detection_matrix() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let (prepare_left, prepare_right) = sample_double_vote_pair(&ctx);

    let prepare =
        check_double_vote(&prepare_left, &prepare_right).expect("bare_prepare_conflict must emit");
    assert_eq!(prepare.kind, EvidenceKind::DoublePrepare);
    let swapped_prepare = check_double_vote(&prepare_right, &prepare_left)
        .expect("bare_swapped_prepare_conflict must emit");
    assert_eq!(prepare.kind, swapped_prepare.kind);
    assert_eq!(evidence_key(&prepare), evidence_key(&swapped_prepare));

    let (mut commit_left, mut commit_right) = sample_double_vote_pair(&ctx);
    commit_left.phase = Phase::Commit;
    commit_right.phase = Phase::Commit;
    ctx.sign_vote(&mut commit_left);
    ctx.sign_vote(&mut commit_right);
    let commit_block = check_double_vote(&commit_left, &commit_right)
        .expect("bare_commit_block_conflict must emit");
    assert_eq!(commit_block.kind, EvidenceKind::DoubleCommit);

    let (mut root_left, mut root_right) = sample_double_vote_pair(&ctx);
    root_left.phase = Phase::Commit;
    root_right.phase = Phase::Commit;
    root_right.block_hash = root_left.block_hash;
    root_right.post_state_root = Hash::prehashed([0xD1; Hash::LENGTH]);
    ctx.sign_vote(&mut root_left);
    ctx.sign_vote(&mut root_right);
    let commit_root =
        check_double_vote(&root_left, &root_right).expect("bare_commit_root_conflict must emit");
    assert_eq!(commit_root.kind, EvidenceKind::DoubleCommit);

    let (mut cross_prepare, mut cross_commit) = sample_double_vote_pair(&ctx);
    cross_prepare.phase = Phase::Prepare;
    cross_commit.phase = Phase::Commit;
    ctx.sign_vote(&mut cross_prepare);
    ctx.sign_vote(&mut cross_commit);
    let cross_phase = check_double_vote(&cross_prepare, &cross_commit)
        .expect("bare_cross_phase_prepare_commit must emit");
    let cross_phase_swapped = check_double_vote(&cross_commit, &cross_prepare)
        .expect("bare_cross_phase_commit_prepare must emit");
    assert_eq!(cross_phase.kind, EvidenceKind::DoubleCommit);
    assert_eq!(cross_phase_swapped.kind, EvidenceKind::DoubleCommit);
    assert_eq!(
        evidence_key(&cross_phase),
        evidence_key(&cross_phase_swapped)
    );

    let mut same_hash_prepare_right = prepare_right.clone();
    same_hash_prepare_right.block_hash = prepare_left.block_hash;
    ctx.sign_vote(&mut same_hash_prepare_right);
    assert!(
        check_double_vote(&prepare_left, &same_hash_prepare_right).is_none(),
        "bare_same_hash_prepare must not emit"
    );

    let mut same_roots_commit_right = commit_right.clone();
    same_roots_commit_right.block_hash = commit_left.block_hash;
    same_roots_commit_right.parent_state_root = commit_left.parent_state_root;
    same_roots_commit_right.post_state_root = commit_left.post_state_root;
    ctx.sign_vote(&mut same_roots_commit_right);
    assert!(
        check_double_vote(&commit_left, &same_roots_commit_right).is_none(),
        "bare_same_hash_commit_same_roots must not emit"
    );

    let mut height_mismatch = prepare_right.clone();
    height_mismatch.height += 1;
    ctx.sign_vote(&mut height_mismatch);
    assert!(check_double_vote(&prepare_left, &height_mismatch).is_none());

    let mut epoch_mismatch = prepare_right.clone();
    epoch_mismatch.epoch += 1;
    ctx.sign_vote(&mut epoch_mismatch);
    assert!(check_double_vote(&prepare_left, &epoch_mismatch).is_none());

    let mut signer_mismatch = prepare_right.clone();
    signer_mismatch.signer += 1;
    ctx.sign_vote(&mut signer_mismatch);
    assert!(check_double_vote(&prepare_left, &signer_mismatch).is_none());

    let mut bad_phase = prepare_right.clone();
    bad_phase.phase = Phase::NewView;
    assert!(check_double_vote(&prepare_left, &bad_phase).is_none());

    let ctx_same = check_double_vote_with_context(&prepare_left, &prepare_right, &context)
        .expect("ctx_same_peer_same_index must emit");
    assert_eq!(ctx_same.kind, EvidenceKind::DoublePrepare);

    let height = prepare_left.height;
    let base_view = 0;
    let target_signer = 2;
    let target_keypair = ctx.signer_keypair_for_view(target_signer, height, base_view);
    let rotated_view = (1..16)
        .find(|view| {
            ctx.signer_index_for_keypair_at_view(target_keypair, height, *view) != target_signer
        })
        .expect("test topology should rotate signer indices across views");
    let rotated_signer = ctx.signer_index_for_keypair_at_view(target_keypair, height, rotated_view);
    let mut rotated_left = prepare_left.clone();
    rotated_left.view = base_view;
    rotated_left.signer = target_signer;
    rotated_left.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xD2; Hash::LENGTH]));
    let mut rotated_right = rotated_left.clone();
    rotated_right.view = rotated_view;
    rotated_right.signer = rotated_signer;
    rotated_right.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xD3; Hash::LENGTH]));
    ctx.sign_vote(&mut rotated_left);
    ctx.sign_vote(&mut rotated_right);
    assert!(
        check_double_vote_with_context(&rotated_left, &rotated_right, &context).is_none(),
        "ctx_same_peer_rotated_index must not treat later-view voting as equivocation"
    );

    let mut cross_view_left = prepare_left.clone();
    cross_view_left.view = 0;
    cross_view_left.signer = 1;
    let cross_view_keypair =
        ctx.signer_keypair_for_view(cross_view_left.signer, height, cross_view_left.view);
    let mut cross_view_right = cross_view_left.clone();
    cross_view_right.view = rotated_view;
    cross_view_right.signer =
        ctx.signer_index_for_keypair_at_view(cross_view_keypair, height, rotated_view);
    cross_view_right.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xD4; Hash::LENGTH]));
    ctx.sign_vote(&mut cross_view_left);
    ctx.sign_vote(&mut cross_view_right);
    assert!(
        check_double_vote_with_context(&cross_view_left, &cross_view_right, &context).is_none(),
        "ctx_cross_view_same_peer must not emit"
    );

    let raw_signer = 0;
    let raw_base_peer = rotated_peer_at(&ctx, height, 0, raw_signer);
    let different_peer_view = (1..16)
        .find(|view| rotated_peer_at(&ctx, height, *view, raw_signer) != raw_base_peer)
        .expect("test topology should rotate raw index to a different peer");
    let mut raw_left = prepare_left.clone();
    raw_left.view = 0;
    raw_left.signer = raw_signer;
    let mut raw_right = raw_left.clone();
    raw_right.view = different_peer_view;
    raw_right.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xD5; Hash::LENGTH]));
    ctx.sign_vote(&mut raw_left);
    ctx.sign_vote(&mut raw_right);
    assert!(
        check_double_vote_with_context(&raw_left, &raw_right, &context).is_none(),
        "ctx_same_raw_different_peer must not emit"
    );

    let mut out_of_range_first = prepare_left.clone();
    out_of_range_first.signer =
        u32::try_from(ctx.topology.as_ref().len() + 1).expect("test topology length fits u32");
    assert!(
        check_double_vote_with_context(&out_of_range_first, &prepare_right, &context).is_none(),
        "ctx_out_of_range_first must not emit"
    );

    let mut out_of_range_second = prepare_right.clone();
    out_of_range_second.signer =
        u32::try_from(ctx.topology.as_ref().len() + 1).expect("test topology length fits u32");
    assert!(
        check_double_vote_with_context(&prepare_left, &out_of_range_second, &context).is_none(),
        "ctx_out_of_range_second must not emit"
    );

    assert!(
        check_double_vote_with_context(&prepare_left, &same_hash_prepare_right, &context).is_none(),
        "ctx_nonconflict must not emit"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn double_vote_recording_formal_gate_record_control_flow_matrix() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let (v1, v2) = sample_double_vote_pair(&ctx);

    let mut store = EvidenceStore::new();
    let state = test_state();
    let mut nonconflict = v1.clone();
    nonconflict.block_hash = v1.block_hash;
    ctx.sign_vote(&mut nonconflict);
    assert!(
        !record_double_vote(&mut store, &state, &v1, &nonconflict, &context),
        "record_no_evidence must return false"
    );
    assert_eq!(store.entries.len(), 0);
    assert_eq!(state.world.consensus_evidence.view().iter().count(), 0);

    let mut store = EvidenceStore::new();
    let state = test_state();
    let expected = check_double_vote(&v1, &v2).expect("valid double vote expected");
    let expected_key = evidence_key(&expected);
    assert!(
        record_double_vote(&mut store, &state, &v1, &v2, &context),
        "record_new_valid must return true"
    );
    assert!(store.seen.contains(&expected_key));
    assert_eq!(store.entries.len(), 1);
    assert_eq!(state.world.consensus_evidence.view().iter().count(), 1);
    assert!(
        !record_double_vote(&mut store, &state, &v1, &v2, &context),
        "record_store_duplicate must return false"
    );
    assert_eq!(store.entries.len(), 1);
    assert_eq!(state.world.consensus_evidence.view().iter().count(), 1);

    let mut validation_store = EvidenceStore::new();
    let validation_state = test_state();
    let mut unsigned_left = v1.clone();
    let mut unsigned_right = v2.clone();
    unsigned_left.bls_sig.clear();
    unsigned_right.bls_sig.clear();
    assert!(
        check_double_vote_with_context(&unsigned_left, &unsigned_right, &context).is_some(),
        "store-validation case must detect before store validation rejects"
    );
    assert!(
        !record_double_vote(
            &mut validation_store,
            &validation_state,
            &unsigned_left,
            &unsigned_right,
            &context
        ),
        "record_store_validation_reject must return false"
    );
    assert_eq!(validation_store.entries.len(), 0);
    assert_eq!(
        validation_state
            .world
            .consensus_evidence
            .view()
            .iter()
            .count(),
        0
    );

    let mut initial_store = EvidenceStore::new();
    let duplicate_state = test_state();
    assert!(record_double_vote(
        &mut initial_store,
        &duplicate_state,
        &v1,
        &v2,
        &context
    ));
    let mut fresh_store = EvidenceStore::new();
    assert!(
        !record_double_vote(&mut fresh_store, &duplicate_state, &v1, &v2, &context),
        "record_persist_duplicate_fresh_store must return false"
    );
    assert!(fresh_store.seen.contains(&expected_key));
    assert_eq!(fresh_store.entries.len(), 1);
    assert_eq!(
        duplicate_state
            .world
            .consensus_evidence
            .view()
            .iter()
            .count(),
        1
    );

    let stale_state = state_with_horizon(50, 3);
    let (mut stale_left, mut stale_right) = sample_double_vote_pair(&ctx);
    stale_left.height = 40;
    stale_right.height = 40;
    stale_left.view = 2;
    stale_right.view = 2;
    ctx.sign_vote(&mut stale_left);
    ctx.sign_vote(&mut stale_right);
    let stale_expected = check_double_vote(&stale_left, &stale_right)
        .expect("stale double vote should still detect before horizon filtering");
    let stale_key = evidence_key(&stale_expected);
    let mut stale_store = EvidenceStore::new();
    assert!(
        !record_double_vote(
            &mut stale_store,
            &stale_state,
            &stale_left,
            &stale_right,
            &context
        ),
        "record_persist_horizon_reject must return false"
    );
    assert!(stale_store.seen.contains(&stale_key));
    assert_eq!(stale_store.entries.len(), 1);
    assert_eq!(
        stale_state.world.consensus_evidence.view().iter().count(),
        0
    );

    let mut swapped_store = EvidenceStore::new();
    let swapped_state = test_state();
    assert!(record_double_vote(
        &mut swapped_store,
        &swapped_state,
        &v1,
        &v2,
        &context
    ));
    assert!(
        !record_double_vote(&mut swapped_store, &swapped_state, &v2, &v1, &context),
        "record_swapped_duplicate must return false"
    );
    assert_eq!(swapped_store.entries.len(), 1);
    assert_eq!(
        swapped_state.world.consensus_evidence.view().iter().count(),
        1
    );

    let (mut cross_prepare, mut cross_commit) = sample_double_vote_pair(&ctx);
    cross_prepare.phase = Phase::Prepare;
    cross_commit.phase = Phase::Commit;
    ctx.sign_vote(&mut cross_prepare);
    ctx.sign_vote(&mut cross_commit);
    let mut cross_store = EvidenceStore::new();
    let cross_state = test_state();
    assert!(record_double_vote(
        &mut cross_store,
        &cross_state,
        &cross_prepare,
        &cross_commit,
        &context
    ));
    let cross_record = cross_state
        .world
        .consensus_evidence
        .view()
        .iter()
        .next()
        .expect("cross-phase evidence should persist")
        .1
        .clone();
    assert_eq!(cross_record.evidence.kind, EvidenceKind::DoubleCommit);
    assert!(
        cross_store
            .seen
            .contains(&evidence_key(&cross_record.evidence))
    );

    let (mut root_left, mut root_right) = sample_double_vote_pair(&ctx);
    root_left.phase = Phase::Commit;
    root_right.phase = Phase::Commit;
    root_right.block_hash = root_left.block_hash;
    root_right.post_state_root = Hash::prehashed([0xE1; Hash::LENGTH]);
    ctx.sign_vote(&mut root_left);
    ctx.sign_vote(&mut root_right);
    let mut root_store = EvidenceStore::new();
    let root_state = test_state();
    assert!(record_double_vote(
        &mut root_store,
        &root_state,
        &root_left,
        &root_right,
        &context
    ));
    let root_record = root_state
        .world
        .consensus_evidence
        .view()
        .iter()
        .next()
        .expect("commit-root evidence should persist")
        .1
        .clone();
    assert_eq!(root_record.evidence.kind, EvidenceKind::DoubleCommit);
    assert!(
        root_store
            .seen
            .contains(&evidence_key(&root_record.evidence))
    );
}

#[test]
fn invalid_qc_claims_fail_closed_without_typed_proofs() {
    let ctx = test_context();
    let context = ctx.validation_context();

    let claim = |tag, height, view, bitmap: Vec<u8>| {
        let mut evidence = sample_invalid_qc_evidence(&ctx, tag, height, view);
        let EvidencePayload::InvalidQc { certificate, .. } = &mut evidence.payload else {
            panic!("sample_invalid_qc_evidence must produce invalid QC payload");
        };
        certificate.aggregate.signers_bitmap = bitmap;
        evidence
    };

    for (_case, evidence) in [
        ("empty_bitmap_nonzero", claim(0xF1, 7, 2, Vec::new())),
        ("zero_sentinel_nonempty", claim(0xF2, 0, 0, vec![0x01])),
        ("both_empty_and_zero", claim(0xF3, 0, 0, Vec::new())),
        (
            "empty_bitmap_height_zero_view_nonzero",
            claim(0xF4, 0, 5, Vec::new()),
        ),
        ("height_zero_alone_nonempty", claim(0xF5, 0, 3, vec![0x01])),
        ("view_zero_alone_nonempty", claim(0xF6, 3, 0, vec![0x01])),
        (
            "structurally_plausible_nonempty_nonzero",
            claim(0xF7, 3, 1, vec![0x01]),
        ),
    ] {
        assert_invalid_evidence_rejected(
            &context,
            &evidence,
            EvidenceValidationError::UnverifiableInvalidQc,
        );
    }
}

#[test]
fn detect_double_prevote() {
    let ctx = test_context();
    let mut v1 = test_vote(2, Phase::Prepare, 5, 7, 0, 1);
    let mut v2 = v1.clone();
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([3; 32]));
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);
    let ev = check_double_vote(&v1, &v2).expect("should detect double vote");
    assert!(matches!(ev.kind, EvidenceKind::DoublePrepare));
}

#[test]
fn detect_double_precommit() {
    let ctx = test_context();
    let (mut v1, mut v2) = sample_double_vote_pair(&ctx);
    v1.phase = Phase::Commit;
    v2.phase = Phase::Commit;
    let parent_root = iroha_crypto::Hash::prehashed([0xA1; 32]);
    let post_root = iroha_crypto::Hash::prehashed([0xA2; 32]);
    v1.parent_state_root = parent_root;
    v1.post_state_root = post_root;
    v2.parent_state_root = parent_root;
    v2.post_state_root = post_root;
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);
    let ev = check_double_vote(&v1, &v2).expect("should detect double vote");
    assert!(matches!(ev.kind, EvidenceKind::DoubleCommit));
}

#[test]
fn double_vote_detects_commit_root_mismatch() {
    let ctx = test_context();
    let parent_root = iroha_crypto::Hash::prehashed([0xA1; 32]);
    let post_root = iroha_crypto::Hash::prehashed([0xA2; 32]);
    let other_post_root = iroha_crypto::Hash::prehashed([0xA3; 32]);
    let mut v1 = test_vote(0x22, Phase::Commit, 9, 2, 1, 1);
    v1.parent_state_root = parent_root;
    v1.post_state_root = post_root;
    let mut v2 = v1.clone();
    v2.post_state_root = other_post_root;
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);
    let ev = check_double_vote(&v1, &v2).expect("commit root mismatch must yield evidence");
    assert!(matches!(ev.kind, EvidenceKind::DoubleCommit));
}

#[test]
fn double_vote_requires_distinct_block_hashes() {
    let ctx = test_context();
    let mut v1 = test_vote(0x10, Phase::Prepare, 11, 3, 0, 1);
    ctx.sign_vote(&mut v1);
    let v2 = v1.clone();
    assert!(
        check_double_vote(&v1, &v2).is_none(),
        "identical votes should not yield double-vote evidence"
    );
}

#[test]
fn double_vote_requires_matching_height_view_and_epoch() {
    let ctx = test_context();
    let mut v1 = test_vote(0x20, Phase::Commit, 5, 2, 0, 7);
    ctx.sign_vote(&mut v1);
    let mut v2 = v1.clone();
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x21; 32]));
    v2.height += 1;
    v2.view += 1;
    ctx.sign_vote(&mut v2);
    assert!(
        check_double_vote(&v1, &v2).is_none(),
        "height mismatch must not produce double-vote evidence"
    );

    v2.height = v1.height;
    v2.view = v1.view.saturating_add(1);
    v2.epoch = v1.epoch;
    ctx.sign_vote(&mut v2);
    assert!(
        check_double_vote(&v1, &v2).is_none(),
        "a legitimate later-view vote must not produce double-vote evidence"
    );

    // Restore view but change epoch to confirm epoch mismatch rejects evidence too.
    v2.height = v1.height;
    v2.view = v1.view;
    v2.epoch = 1;
    ctx.sign_vote(&mut v2);
    assert!(
        check_double_vote(&v1, &v2).is_none(),
        "epoch mismatch must not produce double-vote evidence"
    );
}

#[test]
fn double_vote_requires_same_signer() {
    let ctx = test_context();
    let mut v1 = test_vote(0x30, Phase::Prepare, 8, 4, 0, 3);
    ctx.sign_vote(&mut v1);
    let mut v2 = v1.clone();
    v2.signer = 4;
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x31; 32]));
    ctx.sign_vote(&mut v2);
    assert!(
        check_double_vote(&v1, &v2).is_none(),
        "votes from different signers must not emit double-vote evidence"
    );
}

#[test]
fn double_vote_detects_cross_phase_conflict() {
    let ctx = test_context();
    let mut v1 = test_vote(0x33, Phase::Prepare, 12, 6, 0, 1);
    let mut v2 = v1.clone();
    v2.phase = super::super::consensus::Phase::Commit;
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x34; 32]));
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);

    let evidence = check_double_vote(&v1, &v2).expect("cross-phase conflict must emit evidence");
    assert_eq!(evidence.kind, EvidenceKind::DoubleCommit);
}

#[test]
fn double_vote_phase_must_match_kind() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut v1 = test_vote(0x40, Phase::Commit, 6, 9, 0, 2);
    let mut v2 = v1.clone();
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x41; 32]));
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);

    let forged = double_vote_evidence(EvidenceKind::DoublePrepare, v1.clone(), v2.clone());
    assert_eq!(
        validate_evidence(&forged, &context),
        Err(EvidenceValidationError::PhaseKindMismatch)
    );

    let valid = double_vote_evidence(EvidenceKind::DoubleCommit, v1, v2);
    assert!(validate_evidence(&valid, &context).is_ok());
}

#[test]
fn validate_double_vote_accepts_cross_phase_conflict() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut v1 = test_vote(0x43, Phase::Prepare, 14, 7, 0, 2);
    let mut v2 = v1.clone();
    v2.phase = Phase::Commit;
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x44; 32]));
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);

    let ev = double_vote_evidence(EvidenceKind::DoubleCommit, v1, v2);
    assert!(validate_evidence(&ev, &context).is_ok());
}

#[test]
fn legitimate_cross_view_votes_cannot_persist_or_reach_staking_key() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut v1 = test_vote(0x46, Phase::Commit, 15, 2, 0, 3);
    let mut v2 = v1.clone();
    v2.view = v1.view.saturating_add(1);
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x47; 32]));
    let signer_keypair = ctx.signer_keypair_for_view(v1.signer, v1.height, v1.view);
    v2.signer = ctx.signer_index_for_keypair_at_view(signer_keypair, v2.height, v2.view);
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);

    let ev = double_vote_evidence(EvidenceKind::DoubleCommit, v1, v2);
    assert_invalid_evidence_rejected(&context, &ev, EvidenceValidationError::ViewMismatch);
}

#[test]
fn validate_double_vote_rejects_same_block_hash() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut vote = test_vote(0x42, Phase::Prepare, 9, 1, 0, 5);
    ctx.sign_vote(&mut vote);
    let forged = double_vote_evidence(EvidenceKind::DoublePrepare, vote.clone(), vote.clone());
    assert_eq!(
        validate_evidence(&forged, &context),
        Err(EvidenceValidationError::BlockHashMatch)
    );
}

#[test]
fn validate_double_vote_rejects_epoch_mismatch() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut v1 = test_vote(0x43, Phase::Prepare, 4, 3, 1, 6);
    ctx.sign_vote(&mut v1);
    let mut v2 = v1.clone();
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x44; 32]));
    v2.epoch = 2;
    ctx.sign_vote(&mut v2);
    let forged = double_vote_evidence(EvidenceKind::DoublePrepare, v1, v2);
    assert_eq!(
        validate_evidence(&forged, &context),
        Err(EvidenceValidationError::EpochMismatch)
    );
}

#[test]
fn validate_double_vote_rejects_signer_mismatch() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut v1 = test_vote(0x45, Phase::Prepare, 7, 5, 0, 3);
    ctx.sign_vote(&mut v1);
    let mut v2 = v1.clone();
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x46; 32]));
    v2.signer = 4;
    ctx.sign_vote(&mut v2);
    let forged = double_vote_evidence(EvidenceKind::DoublePrepare, v1, v2);
    assert_eq!(
        validate_evidence(&forged, &context),
        Err(EvidenceValidationError::SignerMismatch)
    );
}

#[test]
fn kind_payload_mismatch_is_rejected() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut v1 = test_vote(0x50, Phase::Prepare, 10, 1, 0, 1);
    let mut v2 = test_vote(0x51, Phase::Prepare, 10, 1, 0, 1);
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);
    let ev = double_vote_evidence(EvidenceKind::InvalidQc, v1, v2);
    assert_eq!(
        validate_evidence(&ev, &context),
        Err(EvidenceValidationError::KindPayloadMismatch)
    );
}

#[test]
fn store_deduplicates() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut v1 = test_vote(4, Phase::Commit, 1, 1, 0, 0);
    let mut v2 = v1.clone();
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([5; 32]));
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);
    let ev = check_double_vote(&v1, &v2).unwrap();
    let mut store = EvidenceStore::new();
    assert!(store.insert(&ev, &context));
    assert!(!store.insert(&ev, &context));
    // Listing contains exactly one
    assert_eq!(store.entries.len(), 1);
}

#[test]
fn store_rejects_invalid_evidence() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut v = test_vote(0x60, Phase::Prepare, 3, 2, 0, 5);
    ctx.sign_vote(&mut v);
    let forged = double_vote_evidence(EvidenceKind::DoublePrepare, v.clone(), v.clone());
    let mut store = EvidenceStore::new();
    assert!(
        !store.insert(&forged, &context),
        "forged double-vote evidence must be rejected"
    );
    assert!(store.entries.is_empty());
}

#[test]
fn persist_record_rejects_invalid_double_vote() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let state = test_state();
    let mut v = test_vote(0x70, Phase::Prepare, 12, 4, 0, 6);
    ctx.sign_vote(&mut v);
    let forged = double_vote_evidence(EvidenceKind::DoublePrepare, v.clone(), v.clone());
    assert!(
        !persist_record(&state, &forged, &context),
        "persist_record must ignore invalid double-vote evidence"
    );
    let view = state.world.consensus_evidence.view();
    assert_eq!(view.iter().count(), 0);
}

include!("../signature_missing_test.rs");

#[test]
fn persist_record_rejects_truncated_signature_mutation() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let evidence = double_vote_with(&ctx, DoubleVoteMutation::TruncatedSignature);
    assert_invalid_evidence_rejected(
        &context,
        &evidence,
        EvidenceValidationError::SignatureTruncated,
    );
}

#[test]
fn persist_record_rejects_invalid_signature_payload() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut evidence = double_vote_with(&ctx, DoubleVoteMutation::None);
    if let EvidencePayload::DoubleVote { v1, v2 } = &mut evidence.payload {
        if let Some(byte) = v1.bls_sig.first_mut() {
            *byte ^= 0x5A;
        }
        if let Some(byte) = v2.bls_sig.first_mut() {
            *byte ^= 0xA5;
        }
    }
    assert_invalid_evidence_rejected(
        &context,
        &evidence,
        EvidenceValidationError::SignatureInvalid,
    );
}

#[test]
fn persist_record_rejects_duplicate_signer_mutation() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let evidence = double_vote_with(&ctx, DoubleVoteMutation::Signer);
    assert_invalid_evidence_rejected(&context, &evidence, EvidenceValidationError::SignerMismatch);
}

#[test]
fn persist_record_rejects_height_mismatch_mutation() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let evidence = double_vote_with(&ctx, DoubleVoteMutation::Height);
    assert_invalid_evidence_rejected(&context, &evidence, EvidenceValidationError::HeightMismatch);
}

#[test]
fn persist_record_rejects_cross_view_mutation_before_signer_resolution() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let evidence = double_vote_with(&ctx, DoubleVoteMutation::View);
    assert_invalid_evidence_rejected(&context, &evidence, EvidenceValidationError::ViewMismatch);
}

#[test]
fn persist_record_rejects_epoch_mismatch_mutation() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let evidence = double_vote_with(&ctx, DoubleVoteMutation::Epoch);
    assert_invalid_evidence_rejected(&context, &evidence, EvidenceValidationError::EpochMismatch);
}

#[test]
fn persist_record_rejects_phase_kind_mismatch_mutation() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let (v1, v2) = sample_double_vote_pair(&ctx);
    // Keep block hashes distinct but forge the evidence kind to mismatch the vote phase.
    let evidence = double_vote_evidence(EvidenceKind::DoubleCommit, v1, v2);
    assert_invalid_evidence_rejected(
        &context,
        &evidence,
        EvidenceValidationError::PhaseKindMismatch,
    );
}

#[test]
fn persist_record_rejects_kind_payload_mismatch_mutation() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let proposal = Proposal {
        header: ConsensusBlockHeader {
            parent_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x90; 32])),
            tx_root: Hash::prehashed([0x91; 32]),
            state_root: Hash::prehashed([0x92; 32]),
            proposer: 7,
            height: 42,
            view: 3,
            epoch: 2,
            highest_qc: QcHeaderRef {
                height: 41,
                view: 2,
                epoch: 2,
                subject_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed(
                    [0x93; 32],
                )),
                phase: Phase::Commit,
            },
        },
        payload_hash: Hash::prehashed([0x94; 32]),
    };
    let evidence = Evidence {
        kind: EvidenceKind::InvalidQc,
        payload: EvidencePayload::InvalidProposal {
            proposal,
            reason: "forged payload variant".to_owned(),
        },
    };
    assert_invalid_evidence_rejected(
        &context,
        &evidence,
        EvidenceValidationError::KindPayloadMismatch,
    );
}

#[test]
fn persist_record_rejects_unverified_proposal_height_claim() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let proposal = Proposal {
        header: ConsensusBlockHeader {
            parent_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xA0; 32])),
            tx_root: Hash::prehashed([0xA1; 32]),
            state_root: Hash::prehashed([0xA2; 32]),
            proposer: 3,
            height: 40,
            view: 5,
            epoch: 1,
            highest_qc: QcHeaderRef {
                height: 40,
                view: 4,
                epoch: 1,
                subject_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed(
                    [0xA3; 32],
                )),
                phase: Phase::Commit,
            },
        },
        payload_hash: Hash::prehashed([0xA4; 32]),
    };
    let evidence = Evidence {
        kind: EvidenceKind::InvalidProposal,
        payload: EvidencePayload::InvalidProposal {
            proposal,
            reason: "stale highest_qc height".to_owned(),
        },
    };
    assert_invalid_evidence_rejected(
        &context,
        &evidence,
        EvidenceValidationError::UnverifiableInvalidProposal,
    );
}

#[test]
fn persist_record_rejects_plausible_proposal_without_invalidity_proof() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let parent = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xA5; 32]));
    let proposal = Proposal {
        header: ConsensusBlockHeader {
            parent_hash: parent,
            tx_root: Hash::prehashed([0xA6; 32]),
            state_root: Hash::prehashed([0xA7; 32]),
            proposer: 4,
            height: 41,
            view: 0,
            epoch: 1,
            highest_qc: QcHeaderRef {
                height: 40,
                view: 6,
                epoch: 1,
                subject_block_hash: parent,
                phase: Phase::Commit,
            },
        },
        payload_hash: Hash::prehashed([0xA9; 32]),
    };
    let evidence = Evidence {
        kind: EvidenceKind::InvalidProposal,
        payload: EvidencePayload::InvalidProposal {
            proposal,
            reason: "view reset after height advance".to_owned(),
        },
    };
    assert_invalid_evidence_rejected(
        &context,
        &evidence,
        EvidenceValidationError::UnverifiableInvalidProposal,
    );
}

#[test]
fn persist_record_rejects_unverified_proposal_parent_claim() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let proposal = Proposal {
        header: ConsensusBlockHeader {
            parent_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xAA; 32])),
            tx_root: Hash::prehashed([0xAB; 32]),
            state_root: Hash::prehashed([0xAC; 32]),
            proposer: 5,
            height: 60,
            view: 8,
            epoch: 2,
            highest_qc: QcHeaderRef {
                height: 59,
                view: 7,
                epoch: 2,
                subject_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed(
                    [0xAD; 32],
                )),
                phase: Phase::Commit,
            },
        },
        payload_hash: Hash::prehashed([0xAE; 32]),
    };
    let evidence = Evidence {
        kind: EvidenceKind::InvalidProposal,
        payload: EvidencePayload::InvalidProposal {
            proposal,
            reason: "parent/qc mismatch".to_owned(),
        },
    };
    assert_invalid_evidence_rejected(
        &context,
        &evidence,
        EvidenceValidationError::UnverifiableInvalidProposal,
    );
}

#[test]
fn censorship_evidence_accepts_quorum_receipts() {
    let ctx = EvidenceTestContext::new(4);
    let context = ctx.validation_context();
    let tx_hash = sample_tx_hash(0xDD);
    let required = ctx.topology.min_votes_for_view_change();
    let receipts: Vec<_> = (0..required)
        .map(|idx| submission_receipt_for(&ctx, idx, tx_hash, 10))
        .collect();
    let evidence = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship { tx_hash, receipts },
    };
    assert!(validate_evidence(&evidence, &context).is_ok());
    let mut store = EvidenceStore::new();
    assert!(store.insert(&evidence, &context));
}

#[test]
fn censorship_evidence_dedups_receipt_order() {
    let ctx = EvidenceTestContext::new(4);
    let context = ctx.validation_context();
    let tx_hash = sample_tx_hash(0xEE);
    let required = ctx.topology.min_votes_for_view_change();
    let receipts: Vec<_> = (0..required)
        .map(|idx| submission_receipt_for(&ctx, idx, tx_hash, 10))
        .collect();
    let mut reversed = receipts.clone();
    reversed.reverse();

    let evidence = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship { tx_hash, receipts },
    };
    let reordered = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship {
            tx_hash,
            receipts: reversed,
        },
    };

    assert_eq!(evidence_key(&evidence), evidence_key(&reordered));

    let mut store = EvidenceStore::new();
    assert!(store.insert(&evidence, &context));
    assert!(
        !store.insert(&reordered, &context),
        "reordered receipts should not create a new evidence entry"
    );
}

#[test]
fn censorship_subject_height_uses_latest_receipt() {
    let ctx = EvidenceTestContext::new(4);
    let tx_hash = sample_tx_hash(0xEF);
    let receipts = vec![
        submission_receipt_for(&ctx, 0, tx_hash, 5),
        submission_receipt_for(&ctx, 1, tx_hash, 12),
        submission_receipt_for(&ctx, 2, tx_hash, 9),
    ];
    let evidence = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship { tx_hash, receipts },
    };

    let (height, view) = evidence_subject_height_view(&evidence);
    assert_eq!(height, Some(12));
    assert_eq!(view, None);
}

#[test]
fn double_vote_evidence_dedups_vote_order() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let (v1, v2) = sample_double_vote_pair(&ctx);
    let evidence = double_vote_evidence(EvidenceKind::DoublePrepare, v1.clone(), v2.clone());
    let reordered = double_vote_evidence(EvidenceKind::DoublePrepare, v2, v1);

    assert_eq!(evidence_key(&evidence), evidence_key(&reordered));

    let mut store = EvidenceStore::new();
    assert!(store.insert(&evidence, &context));
    assert!(
        !store.insert(&reordered, &context),
        "reordered votes should not create a new evidence entry"
    );
}

#[test]
fn censorship_evidence_rejects_invalid_receipts() {
    let ctx = EvidenceTestContext::new(4);
    let context = ctx.validation_context();
    let tx_hash = sample_tx_hash(0xDE);

    let missing = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship {
            tx_hash,
            receipts: Vec::new(),
        },
    };
    assert_invalid_evidence_rejected(&context, &missing, EvidenceValidationError::ReceiptMissing);

    let mismatched = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship {
            tx_hash: sample_tx_hash(0xDF),
            receipts: vec![submission_receipt_for(&ctx, 0, tx_hash, 10)],
        },
    };
    assert_invalid_evidence_rejected(
        &context,
        &mismatched,
        EvidenceValidationError::ReceiptTxHashMismatch,
    );

    let outsider = checked_bls_keypair();
    let payload = TransactionSubmissionReceiptPayload {
        tx_hash,
        entrypoint_hash: HashOf::from_untyped_unchecked(Hash::from(tx_hash)),
        signed_transaction_hash: Some(tx_hash),
        submitted_at_ms: 1,
        submitted_at_height: 3,
        signer: outsider.public_key().clone(),
    };
    let outsider_receipt = TransactionSubmissionReceipt::sign(payload, &outsider);
    let outsider_ev = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship {
            tx_hash,
            receipts: vec![outsider_receipt],
        },
    };
    assert_invalid_evidence_rejected(
        &context,
        &outsider_ev,
        EvidenceValidationError::ReceiptSignerOutOfTopology,
    );

    let invalid_sig = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship {
            tx_hash,
            receipts: vec![submission_receipt_with_invalid_signature(
                &ctx, 0, tx_hash, 3,
            )],
        },
    };
    assert_invalid_evidence_rejected(
        &context,
        &invalid_sig,
        EvidenceValidationError::ReceiptSignatureInvalid,
    );

    let below_quorum = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship {
            tx_hash,
            receipts: vec![submission_receipt_for(&ctx, 0, tx_hash, 3)],
        },
    };
    assert_invalid_evidence_rejected(
        &context,
        &below_quorum,
        EvidenceValidationError::ReceiptQuorumMissing,
    );
}

#[test]
fn persist_record_rejects_mixed_manifest_payloads() {
    let ctx = test_context();
    let context = ctx.validation_context();
    for (kind, payload, expected) in mismatched_payload_cases(&ctx) {
        let evidence = Evidence { kind, payload };
        assert_invalid_evidence_rejected(&context, &evidence, expected);
    }
}

#[test]
#[allow(clippy::type_complexity)]
#[allow(clippy::too_many_lines)]
fn fuzz_invalid_double_vote_mutations_are_rejected() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut rng = StdRng::seed_from_u64(0xF0_0D);
    let cases: &[(fn(&mut Vote, &mut Vote), EvidenceValidationError)] = &[
        (
            |_, v2| v2.signer = v2.signer.saturating_add(1),
            EvidenceValidationError::SignerMismatch,
        ),
        (
            |_, v2| v2.height = v2.height.saturating_add(1),
            EvidenceValidationError::HeightMismatch,
        ),
        (
            |_, v2| v2.view = v2.view.saturating_add(1),
            EvidenceValidationError::ViewMismatch,
        ),
        (
            |v1, v2| {
                v2.block_hash = v1.block_hash;
            },
            EvidenceValidationError::BlockHashMatch,
        ),
        (
            |v1, v2| {
                v1.bls_sig.truncate(super::MIN_BLS_SIGNATURE_LEN / 2);
                v2.bls_sig.truncate(super::MIN_BLS_SIGNATURE_LEN / 2);
            },
            EvidenceValidationError::SignatureTruncated,
        ),
        (
            |_, v2| v2.epoch = v2.epoch.saturating_add(1),
            EvidenceValidationError::EpochMismatch,
        ),
    ];

    for _ in 0..32 {
        for (mutate, expected) in cases {
            let (mut v1, mut v2) = sample_double_vote_pair(&ctx);
            mutate(&mut v1, &mut v2);
            if !matches!(
                expected,
                EvidenceValidationError::SignatureMissing
                    | EvidenceValidationError::SignatureTruncated
            ) {
                ctx.sign_vote(&mut v1);
                ctx.sign_vote(&mut v2);
            }
            // jitter signatures to ensure encode/decode paths see varied payloads
            let noise: u8 = rng.random();
            v1.bls_sig.push(noise);
            v2.bls_sig.push(noise ^ 0xFF);

            let evidence = double_vote_evidence(EvidenceKind::DoublePrepare, v1, v2);
            assert_invalid_evidence_rejected(&context, &evidence, *expected);
        }
    }

    // Cover signature missing and phase/kind mismatch explicitly.
    let evidence = double_vote_with(&ctx, DoubleVoteMutation::MissingSignature);
    assert_invalid_evidence_rejected(
        &context,
        &evidence,
        EvidenceValidationError::SignatureMissing,
    );

    let (v1, v2) = sample_double_vote_pair(&ctx);
    let forged = double_vote_evidence(EvidenceKind::DoubleCommit, v1, v2);
    assert_invalid_evidence_rejected(
        &context,
        &forged,
        EvidenceValidationError::PhaseKindMismatch,
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn fuzz_evidence_roundtrip_rejects_invalid_cases() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut rng = StdRng::seed_from_u64(0xE1D1_D00D);
    for _ in 0..32 {
        match rng.random::<u8>() % 4 {
            0 => {
                let (v1, mut v2) = sample_double_vote_pair(&ctx);
                let bump = u32::from(rng.random::<u8>() % 8 + 1);
                v2.signer = v2.signer.saturating_add(bump);
                ctx.sign_vote(&mut v2);
                let evidence = double_vote_evidence(EvidenceKind::DoublePrepare, v1, v2);
                assert_invalid_evidence_rejected(
                    &context,
                    &evidence,
                    EvidenceValidationError::SignerMismatch,
                );
            }
            1 => {
                let (v1, mut v2) = sample_double_vote_pair(&ctx);
                if rng.random::<u8>() & 1 == 0 {
                    let delta = rng.random::<u64>() % 4 + 1;
                    v2.height = v2.height.saturating_add(delta);
                    ctx.sign_vote(&mut v2);
                    let evidence = double_vote_evidence(EvidenceKind::DoublePrepare, v1, v2);
                    assert_invalid_evidence_rejected(
                        &context,
                        &evidence,
                        EvidenceValidationError::HeightMismatch,
                    );
                } else {
                    let delta = rng.random::<u64>() % 4 + 1;
                    v2.view = v2.view.saturating_add(delta);
                    ctx.sign_vote(&mut v2);
                    let evidence = double_vote_evidence(EvidenceKind::DoublePrepare, v1, v2);
                    assert_invalid_evidence_rejected(
                        &context,
                        &evidence,
                        EvidenceValidationError::ViewMismatch,
                    );
                }
            }
            2 => {
                let (mut v1, mut v2) = sample_double_vote_pair(&ctx);
                if rng.random::<u8>() & 1 == 0 {
                    v1.bls_sig.clear();
                    v2.bls_sig.clear();
                    let evidence = double_vote_evidence(EvidenceKind::DoublePrepare, v1, v2);
                    assert_invalid_evidence_rejected(
                        &context,
                        &evidence,
                        EvidenceValidationError::SignatureMissing,
                    );
                } else {
                    let bound = u16::try_from(super::MIN_BLS_SIGNATURE_LEN - 1).unwrap();
                    let truncate_to = usize::from(rng.random::<u16>() % bound + 1);
                    v1.bls_sig.truncate(truncate_to);
                    v2.bls_sig.truncate(truncate_to);
                    let evidence = double_vote_evidence(EvidenceKind::DoublePrepare, v1, v2);
                    assert_invalid_evidence_rejected(
                        &context,
                        &evidence,
                        EvidenceValidationError::SignatureTruncated,
                    );
                }
            }
            _ => {
                let horizon = rng.random::<u64>() % 8 + 1;
                let stale_delta = rng.random::<u64>() % 5 + 1;
                let current_height = horizon + stale_delta + (rng.random::<u64>() % 16 + 1);
                let stale_height = current_height - horizon - stale_delta;
                let mut v1;
                let mut v2;
                {
                    let pair = sample_double_vote_pair(&ctx);
                    v1 = pair.0;
                    v2 = pair.1;
                }
                v1.height = stale_height;
                v2.height = stale_height;
                let view = rng.random::<u64>() % 16 + 1;
                v1.view = view;
                v2.view = view;
                let epoch = rng.random::<u64>() % 5;
                v1.epoch = epoch;
                v2.epoch = epoch;
                ctx.sign_vote(&mut v1);
                ctx.sign_vote(&mut v2);
                let evidence =
                    double_vote_evidence(EvidenceKind::DoublePrepare, v1.clone(), v2.clone());

                let bytes = evidence.encode();
                let mut slice = bytes.as_slice();
                let decoded = Evidence::decode(&mut slice).expect("decode stale evidence payload");
                assert_eq!(decoded, evidence);
                assert!(
                    validate_evidence(&decoded, &context).is_ok(),
                    "stale evidence must pass structural validation"
                );

                let state = state_with_horizon(current_height, horizon);
                assert!(
                    !persist_record(&state, &decoded, &context),
                    "stale evidence (current_height={current_height}, horizon={horizon}, subject_height={stale_height}) must not persist"
                );
                let view = state.world.consensus_evidence.view();
                assert_eq!(view.iter().count(), 0);
            }
        }
    }

    let mut cases = mismatched_payload_cases(&ctx);
    cases.shuffle(&mut rng);
    for (kind, payload, expected) in cases {
        let evidence = Evidence { kind, payload };
        assert_invalid_evidence_rejected(&context, &evidence, expected);
    }
}

#[test]
fn persist_record_inserts_once() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let state = test_state();
    let mut v1 = test_vote(6, Phase::Prepare, 3, 2, 0, 4);
    let mut v2 = v1.clone();
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([7; 32]));
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);
    let evidence = check_double_vote(&v1, &v2).expect("double vote expected");

    assert!(persist_record(&state, &evidence, &context));
    // second insertion should be ignored
    assert!(!persist_record(&state, &evidence, &context));

    let view = state.world.consensus_evidence.view();
    let stored: Vec<_> = view.iter().map(|(_, rec)| rec.clone()).collect();
    assert_eq!(stored.len(), 1);
    let rec = &stored[0];
    assert_eq!(rec.evidence, evidence);
    assert_eq!(rec.recorded_at_height, v1.height);
    assert_eq!(rec.recorded_at_view, v1.view);
}

#[test]
fn persist_record_inserts_once_for_precommit() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let state = test_state();
    let (mut v1, mut v2) = sample_double_vote_pair(&ctx);
    v1.phase = Phase::Commit;
    v2.phase = Phase::Commit;
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);
    let evidence = double_vote_evidence(EvidenceKind::DoubleCommit, v1, v2);

    assert!(persist_record(&state, &evidence, &context));
    assert!(
        !persist_record(&state, &evidence, &context),
        "duplicate precommit evidence should be ignored"
    );

    let view = state.world.consensus_evidence.view();
    let stored: Vec<_> = view.iter().map(|(_, rec)| rec.clone()).collect();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].evidence.kind, EvidenceKind::DoubleCommit);
}

#[test]
fn record_double_vote_persists_once() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut store = EvidenceStore::new();
    let state = test_state();
    let (v1, v2) = sample_double_vote_pair(&ctx);

    assert!(
        record_double_vote(&mut store, &state, &v1, &v2, &context),
        "first equivocation must be recorded"
    );
    assert!(
        !record_double_vote(&mut store, &state, &v1, &v2, &context),
        "duplicate equivocation should be deduplicated"
    );

    let view = state.world.consensus_evidence.view();
    let stored: Vec<_> = view.iter().collect();
    assert_eq!(stored.len(), 1);
    assert_eq!(store.entries.len(), 1);
}

#[test]
fn record_double_vote_rejects_persisted_duplicates() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let state = test_state();
    let (v1, v2) = sample_double_vote_pair(&ctx);

    let mut store = EvidenceStore::new();
    assert!(
        record_double_vote(&mut store, &state, &v1, &v2, &context),
        "first equivocation must be recorded"
    );
    assert_eq!(
        state.world.consensus_evidence.view().iter().count(),
        1,
        "evidence should be persisted to WSV"
    );

    // Simulate a restart with a fresh in-memory store.
    let mut fresh_store = EvidenceStore::new();
    assert!(
        !record_double_vote(&mut fresh_store, &state, &v1, &v2, &context),
        "persisted evidence must block duplicates even when the in-memory store is empty"
    );
    assert_eq!(
        state.world.consensus_evidence.view().iter().count(),
        1,
        "WSV must not store duplicates"
    );
    assert_eq!(
        fresh_store.entries.len(),
        1,
        "fresh store should still record the duplicate to avoid relogging"
    );
}

#[test]
fn record_double_vote_handles_precommit_equivocation() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut store = EvidenceStore::new();
    let state = test_state();
    let (mut v1, mut v2) = sample_double_vote_pair(&ctx);
    v1.phase = Phase::Commit;
    v2.phase = Phase::Commit;
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);

    assert!(
        record_double_vote(&mut store, &state, &v1, &v2, &context),
        "precommit equivocation should be recorded"
    );
    let view = state.world.consensus_evidence.view();
    let (_, record) = view.iter().next().expect("evidence must be stored");
    assert_eq!(record.evidence.kind, EvidenceKind::DoubleCommit);
}

#[test]
fn record_double_vote_dedupes_per_phase() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut store = EvidenceStore::new();
    let state = test_state();

    // Prepare equivocation inserts once.
    let (prevote1, prevote2) = sample_double_vote_pair(&ctx);
    assert!(record_double_vote(
        &mut store, &state, &prevote1, &prevote2, &context
    ));
    assert!(
        !record_double_vote(&mut store, &state, &prevote1, &prevote2, &context),
        "duplicate prevote evidence should be ignored"
    );

    // Commit equivocation inserts independently and dedupes.
    let (mut precommit1, mut precommit2) = sample_double_vote_pair(&ctx);
    precommit1.phase = Phase::Commit;
    precommit2.phase = Phase::Commit;
    ctx.sign_vote(&mut precommit1);
    ctx.sign_vote(&mut precommit2);
    assert!(record_double_vote(
        &mut store,
        &state,
        &precommit1,
        &precommit2,
        &context
    ));
    assert!(
        !record_double_vote(&mut store, &state, &precommit1, &precommit2, &context),
        "duplicate precommit evidence should be ignored"
    );

    let view = state.world.consensus_evidence.view();
    let kinds: Vec<EvidenceKind> = view.iter().map(|(_, rec)| rec.evidence.kind).collect();
    assert_eq!(kinds.len(), 2, "one record per phase expected");
    assert!(
        kinds.contains(&EvidenceKind::DoublePrepare) && kinds.contains(&EvidenceKind::DoubleCommit),
        "prevote and precommit evidence should both be persisted"
    );
}

#[test]
fn record_double_vote_detects_cross_phase_conflict() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut store = EvidenceStore::new();
    let state = test_state();
    let (v1, mut v2) = sample_double_vote_pair(&ctx);
    v2.phase = Phase::Commit;
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x90; 32]));
    ctx.sign_vote(&mut v2);

    assert!(
        record_double_vote(&mut store, &state, &v1, &v2, &context),
        "cross-phase conflict must be recorded once"
    );
    assert!(
        !record_double_vote(&mut store, &state, &v1, &v2, &context),
        "duplicate cross-phase conflict should be deduplicated"
    );

    let view = state.world.consensus_evidence.view();
    let (_, record) = view.iter().next().expect("evidence must persist to WSV");
    assert_eq!(record.evidence.kind, EvidenceKind::DoubleCommit);
}

#[test]
fn record_double_vote_dedupes_cross_phase_ordering() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let mut store = EvidenceStore::new();
    let state = test_state();
    let (mut prevote, mut precommit) = sample_double_vote_pair(&ctx);
    prevote.phase = Phase::Prepare;
    precommit.phase = Phase::Commit;
    precommit.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x91; 32]));
    ctx.sign_vote(&mut prevote);
    ctx.sign_vote(&mut precommit);

    assert!(
        record_double_vote(&mut store, &state, &prevote, &precommit, &context),
        "first cross-phase conflict must be recorded"
    );
    assert!(
        !record_double_vote(&mut store, &state, &precommit, &prevote, &context),
        "reversed cross-phase detection should deduplicate the same conflict"
    );

    let view = state.world.consensus_evidence.view();
    assert_eq!(view.iter().count(), 1, "WSV must persist only one record");
    assert_eq!(store.entries.len(), 1, "in-memory store must dedupe");
}

#[test]
fn persist_record_rejects_stale_evidence_replay() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let state = state_with_horizon(50, 3);
    let view = state.view();
    assert_eq!(
        view.world()
            .sumeragi_npos_parameters()
            .map(|params| params.evidence_horizon_blocks()),
        Some(3)
    );
    let current_height = u64::try_from(view.height()).unwrap_or(0);
    assert_eq!(current_height, 50);
    drop(view);

    let mut v1 = test_vote(0xB3, Phase::Prepare, 40, 2, 0, 7);
    let mut v2 = v1.clone();
    v2.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0xB4; 32]));
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);
    let original = check_double_vote(&v1, &v2).expect("double vote expected");
    let encoded = original.encode();
    let mut slice = encoded.as_slice();
    let evidence = Evidence::decode(&mut slice).expect("roundtrip stale evidence");
    assert_eq!(evidence, original);
    assert!(
        !persist_record(&state, &evidence, &context),
        "evidence beyond configured horizon must not persist"
    );
    let view = state.world.consensus_evidence.view();
    assert_eq!(view.iter().count(), 0);
}

#[test]
fn roadmap_invalid_evidence_roundtrip_cases() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let cases: &[EvidenceRoundtripCase] = &[
        (
            "duplicate signer",
            EvidenceValidationError::SignerMismatch,
            roundtrip_case_duplicate_signer,
        ),
        (
            "conflicting height",
            EvidenceValidationError::HeightMismatch,
            roundtrip_case_conflicting_height,
        ),
        (
            "conflicting view",
            EvidenceValidationError::ViewMismatch,
            roundtrip_case_conflicting_view,
        ),
        (
            "forged signature length",
            EvidenceValidationError::SignatureTruncated,
            roundtrip_case_signature_truncated,
        ),
        (
            "mixed manifest payload",
            EvidenceValidationError::KindPayloadMismatch,
            roundtrip_case_mixed_manifest_payload,
        ),
    ];

    for (label, expected, build) in cases {
        let evidence = build(&ctx);
        assert_invalid_evidence_rejected(&context, &evidence, *expected);
        assert!(
            validate_evidence(&evidence, &context).is_err(),
            "{label}: expected structural validation to fail"
        );
    }
}
