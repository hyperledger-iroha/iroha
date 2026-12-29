#[test]
fn verify_fri_query_chain_rejects_challenge_and_layer_length_mismatches() {
    let fri_query = FriQueryOpening {
        initial_index: 0,
        rounds: Vec::new(),
        final_index: 0,
        final_values: vec![1],
        final_merkle_path: Vec::new(),
    };
    let (final_root, _) = single_fri_leaf_root_and_path(0, 0, &[1]);
    let err = verify_fri_query_chain_for_test(0, 1, &fri_query, &[final_root], &[7], &[1], 2)
        .unwrap_err();
    assert!(matches!(
        err,
        Error::FriChallengeLengthMismatch {
            expected: 1,
            actual: 0
        }
    ));

    let round_values = vec![1, 2];
    let folded = fold_fri_values(&round_values, 7);
    let fri_query = FriQueryOpening {
        initial_index: 0,
        rounds: vec![FriRoundOpening {
            round: 0,
            index: 0,
            values: round_values,
            folded_value: folded,
            merkle_path: Vec::new(),
        }],
        final_index: 0,
        final_values: vec![folded],
        final_merkle_path: Vec::new(),
    };
    let err = verify_fri_query_chain_for_test(0, 1, &fri_query, &[final_root], &[7], &[2], 2)
        .unwrap_err();
    assert!(matches!(
        err,
        Error::FriLayerLengthMismatch {
            expected: 2,
            actual: 1
        }
    ));
}

#[test]
fn verify_fri_query_chain_rejects_malformed_round_and_final_roots() {
    let beta = 7;
    let round_values = vec![1, 2];
    let folded = fold_fri_values(&round_values, beta);
    let final_values = vec![folded];
    let (round_root, round_path) = single_fri_leaf_root_and_path(0, 0, &round_values);
    let (final_root, final_path) = single_fri_leaf_root_and_path(1, 0, &final_values);
    let fri_query = FriQueryOpening {
        initial_index: 0,
        rounds: vec![FriRoundOpening {
            round: 0,
            index: 0,
            values: round_values.clone(),
            folded_value: folded,
            merkle_path: round_path,
        }],
        final_index: 0,
        final_values: final_values.clone(),
        final_merkle_path: final_path,
    };

    let mut malformed_round_root = round_root;
    malformed_round_root[8] = 1;
    let err = verify_fri_query_chain_for_test(
        0,
        1,
        &fri_query,
        &[malformed_round_root, final_root],
        &[beta],
        &[2, 1],
        2,
    )
    .unwrap_err();
    assert!(matches!(err, Error::FriLayerMismatch { round: 0 }));

    let mut malformed_final_root = final_root;
    malformed_final_root[8] = 1;
    let err = verify_fri_query_chain_for_test(
        0,
        1,
        &fri_query,
        &[round_root, malformed_final_root],
        &[beta],
        &[2, 1],
        2,
    )
    .unwrap_err();
    assert!(matches!(err, Error::FriLayerMismatch { round: 1 }));
}

#[test]
fn verify_fri_query_chain_rejects_terminal_layer_shape_errors() {
    let fri_query = FriQueryOpening {
        initial_index: 0,
        rounds: Vec::new(),
        final_index: 0,
        final_values: vec![42],
        final_merkle_path: vec![backend::hash_fri_chunk(0, 0, &[42]).unwrap()],
    };
    let err = verify_fri_query_chain_for_test(0, 42, &fri_query, &[], &[], &[1], 2).unwrap_err();
    assert!(matches!(
        err,
        Error::FriLayerLengthMismatch {
            expected: 1,
            actual: 0
        }
    ));

    let mut malformed_root = field_norito::core::to_bytes(1);
    malformed_root[8] = 1;
    let err = verify_fri_query_chain_for_test(0, 42, &fri_query, &[malformed_root], &[], &[1], 2)
        .unwrap_err();
    assert!(matches!(err, Error::FriLayerMismatch { round: 0 }));

    let wrong_root = field_norito::core::to_bytes(1);
    let err = verify_fri_query_chain_for_test(0, 42, &fri_query, &[wrong_root], &[], &[1], 2)
        .unwrap_err();
    assert!(matches!(err, Error::QueryMerklePathMismatch { index: 0 }));
}

#[test]
fn modular_fri_folding_wraps_in_goldilocks_field() {
    assert_eq!(add_mod(GOLDILOCKS_MODULUS - 1, 2), 1);
    assert_eq!(mul_mod(GOLDILOCKS_MODULUS - 1, GOLDILOCKS_MODULUS - 1), 1);

    let values = [3, 4, 5];
    let challenge = 7;
    let expected = values.iter().enumerate().fold(0u128, |acc, (idx, value)| {
        let power = (0..idx).fold(1u128, |power, _| {
            (power * u128::from(challenge)) % u128::from(GOLDILOCKS_MODULUS)
        });
        (acc + u128::from(*value) * power) % u128::from(GOLDILOCKS_MODULUS)
    });
    assert_eq!(
        fold_fri_values(&values, challenge),
        u64::try_from(expected).unwrap()
    );

    let wrapped = fold_fri_values(&[GOLDILOCKS_MODULUS - 1, 2], GOLDILOCKS_MODULUS - 1);
    assert_eq!(wrapped, GOLDILOCKS_MODULUS - 3);
}

#[test]
fn verify_rejects_wrong_air_next_row_opening() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch_with_size(32);
    let mut proof = prover.prove(&batch).unwrap();
    let first = proof
        .air_openings
        .first_mut()
        .expect("expected sampled AIR opening");
    let value = first
        .next_row
        .first_mut()
        .expect("expected next AIR row values");
    *value = value.wrapping_add(1);
    let err = verify(&batch, &proof).unwrap_err();
    assert!(matches!(
        err,
        Error::AirMerklePathMismatch { .. } | Error::AirConstraintMismatch { .. }
    ));
}

#[test]
fn verify_rejects_wrong_air_row_opening() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch_with_size(32);
    let mut proof = prover.prove(&batch).unwrap();
    let first = proof
        .air_openings
        .first_mut()
        .expect("expected at least one AIR opening");
    let value = first
        .current_row
        .first_mut()
        .expect("expected sampled AIR row values");
    *value = value.wrapping_add(1);
    let err = verify(&batch, &proof).unwrap_err();
    assert!(matches!(
        err,
        Error::AirMerklePathMismatch { .. } | Error::AirConstraintMismatch { .. }
    ));
}

#[test]
fn verify_rejects_wrong_air_composition_merkle_path() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch_with_size(32);
    let mut proof = prover.prove(&batch).unwrap();
    let first = proof
        .air_openings
        .first_mut()
        .expect("expected sampled AIR opening");
    let sibling = first
        .composition_path
        .first_mut()
        .expect("expected composition Merkle path");
    *sibling = sibling.wrapping_add(1);
    let err = verify(&batch, &proof).unwrap_err();
    assert!(matches!(err, Error::AirMerklePathMismatch { .. }));
}

#[test]
fn verify_rejects_wrong_air_composition_opening() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch_with_size(32);
    let mut proof = prover.prove(&batch).unwrap();
    let first = proof
        .air_openings
        .first_mut()
        .expect("expected at least one AIR opening");
    first.composition_value = first.composition_value.wrapping_add(1);
    let err = verify(&batch, &proof).unwrap_err();
    assert!(matches!(
        err,
        Error::AirConstraintMismatch { .. } | Error::AirMerklePathMismatch { .. }
    ));
}

#[test]
fn verify_rejects_mismatched_large_batch_by_commitment() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let small_batch = sample_batch();
    let proof = prover.prove(&small_batch).unwrap();
    let large_batch = sample_batch_with_size(DEFAULT_MAX_VERIFY_TRANSITIONS + 1);
    let limits = VerifyLimit::Transitions.limits(large_batch.transitions.len());
    let err = verify_with_limits(&large_batch, &proof, limits).unwrap_err();
    assert!(matches!(err, Error::CommitmentMismatch));
}

#[test]
fn verify_accepts_large_batch_when_limits_allow() {
    let row_count = DEFAULT_MAX_VERIFY_TRANSITIONS + 1;
    let limits = VerifyLimit::Transitions.limits(row_count);
    let (batch, proof) = sample_proof_with_size_and_limits(row_count, limits);
    verify_with_limits(&batch, &proof, limits).unwrap();
}

#[test]
fn verify_rejects_stale_version() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch();
    let mut proof = prover.prove(&batch).unwrap();
    proof.params_version = proof.params_version.wrapping_add(1);
    let err = verify(&batch, &proof).unwrap_err();
    assert!(matches!(err, Error::ParameterVersionMismatch { .. }));
}

#[test]
fn proof_roundtrip_smoke() {
    let proof = Proof {
        protocol_version: PROTOCOL_VERSION,
        params_version: 1,
        parameter: "fastpq-lane-balanced".to_string(),
        trace_commitment: Hash::new([0u8; 4]),
        public_io: PublicIO {
            dsid: [0; 16],
            slot: 42,
            old_root: [1; 32],
            new_root: [2; 32],
            perm_root: [3; 32],
            tx_set_hash: [4; 32],
            ordering_hash: [5; 32],
            permission_hashes: vec![[6; 32]],
        },
        trace_root: [7; 32],
        air_trace_root: [8; 32],
        air_composition_root: [9; 32],
        lookup_root: [10; 32],
        lde_domain_size: 1,
        lookup_grand_product: 11,
        lookup_challenge: 12,
        alphas: vec![13, 14],
        betas: vec![15, 16],
        fri_layers: vec![[17; 32], [18; 32]],
        queries: vec![QueryOpening {
            index: 0,
            value: 123,
            chunk_values: vec![123],
            merkle_path: Vec::new(),
        }],
        air_openings: vec![AirConstraintOpening {
            index: 0,
            current_row: vec![1, 2],
            next_row: vec![3, 4],
            current_row_path: Vec::new(),
            next_row_path: Vec::new(),
            composition_value: 456,
            composition_path: Vec::new(),
        }],
        fri_queries: vec![FriQueryOpening {
            initial_index: 0,
            rounds: vec![FriRoundOpening {
                round: 0,
                index: 0,
                values: vec![456],
                folded_value: 456,
                merkle_path: Vec::new(),
            }],
            final_index: 0,
            final_values: vec![456],
            final_merkle_path: Vec::new(),
        }],
    };
    let first = norito::core::to_bytes(&proof).expect("encode proof");
    let second = norito::core::to_bytes(&proof).expect("re-encode proof deterministically");
    assert_eq!(first, second);
}

#[test]
fn proof_norito_roundtrip_decodes_original() {
    let proof = materialise_sample_artifact(sample_backend_artifact()).unwrap();
    let encoded = norito::core::to_bytes(&proof).expect("encode proof");
    let decoded: Proof = norito::decode_from_bytes(&encoded).expect("decode proof");

    assert_eq!(decoded, proof);
}

#[test]
fn hash_norito_to_bytes_matches_hash_bytes() {
    let raw = [
        0xAA, 0xBB, 0xCC, 0xDD, 0x01, 0x23, 0x45, 0x67, 0x89, 0x10, 0x32, 0x54, 0x76, 0x98, 0xBA,
        0xDC, 0xFE, 0xEF, 0xCD, 0xAB, 0x89, 0x67, 0x45, 0x23, 0x01, 0xFF, 0xEE, 0xDD, 0xCC, 0xBB,
        0xAA, 0x99,
    ];
    let hash = Hash::prehashed(raw);
    assert_eq!(hash_norito::core::to_bytes(&hash), raw);
}

#[test]
fn field_norito_to_bytes_encodes_le() {
    let value = 0x0123_4567_89AB_CDEFu64;
    let encoded = field_norito::core::to_bytes(value);
    assert_eq!(encoded[..8], value.to_le_bytes());
    assert!(encoded[8..].iter().all(|byte| *byte == 0));
    assert_eq!(field_norito::core::from_bytes(&encoded), Some(value));
}

#[test]
fn field_norito_from_bytes_rejects_nonzero_tail() {
    let mut encoded = field_norito::core::to_bytes(7);
    encoded[8] = 1;
    assert_eq!(field_norito::core::from_bytes(&encoded), None);
}
