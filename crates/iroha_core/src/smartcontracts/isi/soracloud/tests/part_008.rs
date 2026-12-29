#[test]
fn registered_bfv_key_switch_decomposition_chain_uses_target_limb_prefix() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluator_chain = registered_bfv_rns_modulus_chain(&params).expect_value();
    let decomposition_chain = registered_bfv_key_switch_decomposition_chain(&params).expect_value();

    assert!(
        decomposition_chain.moduli.len() < evaluator_chain.moduli.len(),
        "registered decomposition chain should be a strict target-limb prefix"
    );
    assert_eq!(
        decomposition_chain.moduli.as_slice(),
        &evaluator_chain.moduli[..decomposition_chain.moduli.len()]
    );
    decomposition_chain
        .validate_for_parameters(&params)
        .expect_value();
    let decomposition_product = decomposition_chain.product().expect_value();
    assert!(
        decomposition_product >= u128::from(params.ciphertext_modulus),
        "decomposition product must cover ciphertext modulus"
    );
    assert!(
        decomposition_product >= 1_u128 << params.decomposition_base_log,
        "decomposition product must cover key-switch decomposition base"
    );
}

#[test]
fn soracloud_bounded_noise_multiply_uses_target_limb_key_switch_bridge() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, evaluation_keys, _transcript, _digest) =
        sample_registered_bounded_noise_bfv_material();
    let inputs = [
        BfvIdentifierCiphertext {
            slots: vec![
                encrypt_bounded_noise_from_seed(
                    &params,
                    &public_key,
                    &[5],
                    b"soracloud-bounded-target-limb-mul-lhs-0",
                )
                .expect_value(),
                encrypt_bounded_noise_from_seed(
                    &params,
                    &public_key,
                    &[7],
                    b"soracloud-bounded-target-limb-mul-lhs-1",
                )
                .expect_value(),
            ],
        },
        BfvIdentifierCiphertext {
            slots: vec![
                encrypt_bounded_noise_from_seed(
                    &params,
                    &public_key,
                    &[3],
                    b"soracloud-bounded-target-limb-mul-rhs-0",
                )
                .expect_value(),
                encrypt_bounded_noise_from_seed(
                    &params,
                    &public_key,
                    &[4],
                    b"soracloud-bounded-target-limb-mul-rhs-1",
                )
                .expect_value(),
            ],
        },
    ];
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Multiply;
    job.requested_multiplication_depth = 1;
    let input_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();
    let expected_output_bound = bfv_multiply_bounded_noise_output_bound(
        &params,
        &evaluation_keys.relinearization_key,
        input_bound,
        input_bound,
    )
    .expect_value();

    let (output, output_bound) = execute_soracloud_fhe_job_with_bounded_noise_bounds(
        &params,
        &evaluation_keys,
        &job,
        &inputs,
        &[input_bound, input_bound],
    )
    .expect_value();
    let plaintext_slots = output
        .slots
        .iter()
        .map(|slot| decrypt_bounded_noise(&params, &secret_key, slot).expect_value()[0])
        .collect::<Vec<_>>();

    assert_eq!(plaintext_slots, vec![15, 28]);
    assert_eq!(output_bound, Some(expected_output_bound));
}

#[test]
fn soracloud_bounded_noise_outer_rotate_uses_target_limb_refresh_bridge() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, mut evaluation_keys, _transcript, _digest) =
        sample_registered_bounded_noise_bfv_material();
    let rotation_key = rotation_key_bounded_noise_from_seed(
        &params,
        &public_key,
        1,
        b"soracloud-bounded-target-limb-outer-rotation",
    )
    .expect_value();
    evaluation_keys.rotation_keys = vec![rotation_key];
    let input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &[11],
                b"soracloud-bounded-target-limb-rotate-slot-0",
            )
            .expect_value(),
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &[13],
                b"soracloud-bounded-target-limb-rotate-slot-1",
            )
            .expect_value(),
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &[17],
                b"soracloud-bounded-target-limb-rotate-slot-2",
            )
            .expect_value(),
        ],
    };
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::RotateLeft;
    job.rotation_steps = 1;
    let input_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();
    let rotate_slot_bounds = vec![input_bound; input.slots.len()];
    let expected_output_bound =
        bfv_rotate_slots_left_bounded_noise_registered_rns_basis_extension_output_bounds(
            &params,
            &evaluation_keys.rotation_keys[0],
            &rotate_slot_bounds,
        )
        .expect_value()
        .into_iter()
        .max();

    let (output, output_bound) = execute_soracloud_fhe_job_with_bounded_noise_bounds(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
    )
    .expect_value();
    let plaintext_slots = output
        .slots
        .iter()
        .map(|slot| decrypt_bounded_noise(&params, &secret_key, slot).expect_value()[0])
        .collect::<Vec<_>>();

    assert_eq!(plaintext_slots, vec![13, 17, 11]);
    assert_eq!(output_bound, expected_output_bound);
}

#[test]
fn soracloud_bounded_noise_packed_rotate_uses_target_limb_key_switch_bridge() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, relinearization_key) =
        keygen_bounded_noise_with_relinearization_from_seed(
            &params,
            b"soracloud-bounded-target-limb-packed-keygen",
        )
        .expect_value();
    let half_rotation = u32::from(params.polynomial_degree) / 2;
    let automorphism_power =
        packed_left_rotation_galois_automorphism_power(&params, half_rotation).expect_value();
    let degree = usize::from(params.polynomial_degree);
    let input_slots = (0..degree)
        .map(|index| u64::try_from(index + 1).expect_value())
        .collect::<Vec<_>>();
    let packed_plaintext = encode_packed_plaintext_slots(&params, &input_slots).expect_value();
    let input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &packed_plaintext,
                b"soracloud-bounded-target-limb-packed-input",
            )
            .expect_value(),
        ],
    };
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: Vec::new(),
        galois_keys: vec![
            galois_key_bounded_noise_from_seed(
                &params,
                &secret_key,
                automorphism_power,
                b"soracloud-bounded-target-limb-packed-galois-key",
            )
            .expect_value(),
        ],
        bootstrap_key: None,
    };
    let mut job = sample_fhe_job(vec![sample_fhe_input_ref(
        "/state/private/bounded-packed-input",
        &norito::to_bytes(&input).expect_value(),
    )]);
    job.operation = FheJobOperationV1::RotateLeft;
    job.rotation_steps = half_rotation;
    let input_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();
    let expected_output_bound = bfv_packed_rotate_left_bounded_noise_output_bound(
        &params,
        &evaluation_keys.galois_keys,
        input_bound,
        job.rotation_steps,
    )
    .expect_value();

    let (output, output_bound) = execute_soracloud_fhe_job_with_bounded_noise_bounds(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
    )
    .expect_value();
    assert_eq!(output.slots.len(), 1);
    let plaintext = decrypt_bounded_noise(&params, &secret_key, &output.slots[0]).expect_value();
    let output_slots = decode_packed_plaintext_slots(&params, &plaintext).expect_value();
    let mut expected_slots = input_slots;
    expected_slots.rotate_left(usize::try_from(half_rotation).expect_value());
    assert_eq!(output_slots, expected_slots);
    assert_eq!(output_bound, Some(expected_output_bound));
}

#[test]
fn soracloud_bounded_noise_bootstrap_uses_registered_rns_basis_extension_refresh_bridge() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, evaluation_keys, _transcript, _digest) =
        sample_registered_bounded_noise_bfv_material();
    let input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &[9, 4],
                b"soracloud-bounded-target-limb-bootstrap-slot-0",
            )
            .expect_value(),
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &[7],
                b"soracloud-bounded-target-limb-bootstrap-slot-1",
            )
            .expect_value(),
        ],
    };
    let mut job = sample_fhe_job(vec![sample_fhe_input_ref(
        "/state/private/bounded-bootstrap-input",
        &norito::to_bytes(&input).expect_value(),
    )]);
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 2;
    let input_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();
    let expected_output_bound = bfv_bootstrap_key_refresh_bounded_noise_output_bound(
        &params,
        evaluation_keys.bootstrap_key.as_ref().expect_value(),
        input_bound,
        job.bootstrap_count,
    )
    .expect_value();

    let (output, output_bound) = execute_soracloud_fhe_job_with_bounded_noise_bounds(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
    )
    .expect_value();

    assert_eq!(output.slots.len(), 2);
    assert_ne!(output.slots, input.slots);
    let slot_0 = decrypt_bounded_noise(&params, &secret_key, &output.slots[0]).expect_value();
    let slot_1 = decrypt_bounded_noise(&params, &secret_key, &output.slots[1]).expect_value();
    assert_eq!(&slot_0[..2], &[9, 4]);
    assert_eq!(slot_1[0], 7);
    assert_eq!(output_bound, Some(expected_output_bound));
}

#[test]
fn soracloud_bounded_noise_bootstrap_full_mode_rejects_multi_count_before_refresh_capacity() {
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, mut evaluation_keys, _transcript, _digest) =
        sample_registered_bounded_noise_bfv_material();
    let input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &[11, 5],
                b"soracloud-bounded-bootstrap-full-mode-input",
            )
            .expect_value(),
        ],
    };
    install_full_bootstrap_material(
        &mut evaluation_keys,
        &params,
        &public_key,
        sample_full_bootstrap_material(&params),
    );
    let mut job = sample_fhe_job(vec![sample_fhe_input_ref(
        "/state/private/bounded-bootstrap-full-mode-input",
        &norito::to_bytes(&input).expect_value(),
    )]);
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 2;

    let err = execute_soracloud_fhe_job_bounded_noise(&params, &evaluation_keys, &job, &[input])
        .expect_error();
    assert_invalid_parameter_contains(err, "bootstrap_count exactly 1");
}

#[test]
fn soracloud_bounded_noise_bootstrap_full_material_requires_artifacts() {
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, mut evaluation_keys, _transcript, _digest) =
        sample_registered_bounded_noise_bfv_material();
    let input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &[13, 8],
                b"soracloud-bounded-bootstrap-full-material-input",
            )
            .expect_value(),
        ],
    };
    install_full_bootstrap_material(
        &mut evaluation_keys,
        &params,
        &public_key,
        sample_full_bootstrap_material(&params),
    );
    let mut job = sample_fhe_job(vec![sample_fhe_input_ref(
        "/state/private/bounded-bootstrap-full-material-input",
        &norito::to_bytes(&input).expect_value(),
    )]);
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;

    let err = execute_soracloud_fhe_job_bounded_noise(&params, &evaluation_keys, &job, &[input])
        .expect_error();
    assert_invalid_parameter_contains(err, "requires governed full-bootstrap circuit artifacts");
}

#[test]
fn soracloud_bounded_noise_bootstrap_full_material_preflight_rejects_drift_and_bad_ciphertext() {
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, mut evaluation_keys, _transcript, _digest) =
        sample_registered_bounded_noise_bfv_material();
    let input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &[21],
                b"soracloud-bounded-bootstrap-full-material-drift-input",
            )
            .expect_value(),
        ],
    };
    install_full_bootstrap_material(
        &mut evaluation_keys,
        &params,
        &public_key,
        sample_full_bootstrap_material(&params),
    );
    evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material
        .as_mut()
        .expect_value()
        .parameter_digest = Hash::new(b"wrong-soracloud-bounded-bootstrap-parameter");
    let mut job = sample_fhe_job(vec![sample_fhe_input_ref(
        "/state/private/bounded-bootstrap-full-material-drift-input",
        &norito::to_bytes(&input).expect_value(),
    )]);
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;

    let err = execute_soracloud_fhe_job_bounded_noise(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "parameter digest");
    let input_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();
    let err = execute_soracloud_fhe_job_with_bounded_noise_bounds(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "parameter digest");

    evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material = Some(sample_full_bootstrap_material(&params));
    let err = execute_soracloud_fhe_job_with_bounded_noise_bounds(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires governed full-bootstrap circuit artifacts");
    let malformed_input = BfvIdentifierCiphertext {
        slots: vec![BfvCiphertext {
            c0: Vec::new(),
            c1: Vec::new(),
        }],
    };
    let err = execute_soracloud_fhe_job_bounded_noise(
        &params,
        &evaluation_keys,
        &job,
        &[malformed_input],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "ciphertext c0 length");
    let err = execute_soracloud_fhe_job_with_bounded_noise_bounds(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[u128::MAX],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "input bounded-noise bound");
}

#[test]
fn soracloud_multi_input_add_matches_plaintext_slots() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, _relinearization_key) =
        keygen_from_seed(&params, b"soracloud-fhe-test-keygen").expect_value();
    let public_parameters = BfvIdentifierPublicParameters {
        parameters: params,
        public_key,
        max_input_bytes: 8,
    };
    let inputs = [
        encrypt_identifier_from_seed(&public_parameters, &[1, 2], b"soracloud-fhe-add-input-1")
            .expect_value(),
        encrypt_identifier_from_seed(&public_parameters, &[3, 4], b"soracloud-fhe-add-input-2")
            .expect_value(),
        encrypt_identifier_from_seed(&public_parameters, &[5, 6], b"soracloud-fhe-add-input-3")
            .expect_value(),
    ];
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let job = sample_fhe_job(Vec::new());

    let output = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &inputs).expect_value();
    let plaintext_slots = output
        .slots
        .iter()
        .map(|slot| decrypt(&params, &secret_key, slot).expect_value()[0])
        .collect::<Vec<_>>();

    assert_eq!(plaintext_slots[0], 6, "length slots add homomorphically");
    assert_eq!(
        plaintext_slots[1], 9,
        "first byte slots add homomorphically"
    );
    assert_eq!(
        plaintext_slots[2], 12,
        "second byte slots add homomorphically"
    );
    assert!(
        plaintext_slots[3..].iter().all(|slot| *slot == 0),
        "unused slots remain zero after three-input add: {plaintext_slots:?}"
    );
}

#[test]
fn soracloud_multi_input_multiply_matches_plaintext_slots() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, _relinearization_key) =
        keygen_from_seed(&params, b"soracloud-fhe-test-keygen").expect_value();
    let public_parameters = BfvIdentifierPublicParameters {
        parameters: params,
        public_key,
        max_input_bytes: 8,
    };
    let inputs = [
        encrypt_identifier_from_seed(&public_parameters, &[2, 3], b"soracloud-fhe-mul-input-1")
            .expect_value(),
        encrypt_identifier_from_seed(&public_parameters, &[4, 5], b"soracloud-fhe-mul-input-2")
            .expect_value(),
        encrypt_identifier_from_seed(&public_parameters, &[6, 7], b"soracloud-fhe-mul-input-3")
            .expect_value(),
    ];
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Multiply;
    job.requested_multiplication_depth =
        bfv_balanced_multiplication_depth(inputs.len()).expect_value();

    let output = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &inputs).expect_value();
    let plaintext_slots = output
        .slots
        .iter()
        .map(|slot| decrypt(&params, &secret_key, slot).expect_value()[0])
        .collect::<Vec<_>>();

    assert_eq!(
        plaintext_slots[0], 8,
        "length slots multiply through the relinerized fold"
    );
    assert_eq!(
        plaintext_slots[1], 48,
        "first byte slots multiply through the relinerized fold"
    );
    assert_eq!(
        plaintext_slots[2], 105,
        "second byte slots multiply through the relinerized fold"
    );
    assert!(
        plaintext_slots[3..].iter().all(|slot| *slot == 0),
        "unused slots remain zero after three-input multiply: {plaintext_slots:?}"
    );
}

#[test]
fn soracloud_multi_input_multiply_rejects_underdeclared_depth() {
    let params = ram_lfe_bfv_parameters_v1();
    let inputs = [
        sample_fhe_envelope(b"\x02\x03", b"soracloud-fhe-depth-left"),
        sample_fhe_envelope(b"\x04\x05", b"soracloud-fhe-depth-middle"),
        sample_fhe_envelope(b"\x06\x07", b"soracloud-fhe-depth-right"),
    ];
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Multiply;
    job.requested_multiplication_depth = 1;

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &inputs).expect_error();
    assert_invalid_parameter_contains(err, "under-declares balanced BFV multiplication depth");
}

#[test]
fn soracloud_fhe_job_residual_metadata_tracks_non_multiply_operations() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let input_bound = bfv_encrypted_zero_refresh_residual_multiple_bound(&params).expect_value();

    let lhs = sample_fhe_envelope(b"alice", b"soracloud-fhe-bound-left");
    let rhs = sample_fhe_envelope(b"bob", b"soracloud-fhe-bound-right");
    let add_job = sample_fhe_job(Vec::new());
    let (_output, add_bound) = execute_soracloud_fhe_job_with_residual_bounds(
        &params,
        &evaluation_keys,
        &add_job,
        &[lhs, rhs],
        &[input_bound, input_bound],
    )
    .expect_value();
    assert_eq!(
        add_bound,
        Some(
            bfv_add_output_residual_multiple_bound(&params, &[input_bound, input_bound])
                .expect_value()
        )
    );

    let rotate_input = sample_fhe_envelope(b"ab", b"soracloud-fhe-bound-rotate");
    let mut rotate_job = sample_fhe_job(Vec::new());
    rotate_job.operation = FheJobOperationV1::RotateLeft;
    rotate_job.rotation_steps = 1;
    let (_output, rotate_bound) = execute_soracloud_fhe_job_with_residual_bounds(
        &params,
        &evaluation_keys,
        &rotate_job,
        std::slice::from_ref(&rotate_input),
        &[input_bound],
    )
    .expect_value();
    let rotation_key = evaluation_keys
        .rotation_keys
        .iter()
        .find(|key| key.rotation_steps == 1)
        .expect_value();
    let rotate_slot_bounds = vec![input_bound; rotate_input.slots.len()];
    let expected_rotate_bound = bfv_rotate_slots_left_output_residual_multiple_bounds(
        &params,
        rotation_key,
        &rotate_slot_bounds,
    )
    .expect_value()
    .into_iter()
    .max();
    assert_eq!(rotate_bound, expected_rotate_bound);

    let mut bootstrap_job = sample_fhe_job(Vec::new());
    bootstrap_job.operation = FheJobOperationV1::Bootstrap;
    bootstrap_job.bootstrap_count = 1;
    let bootstrap_input = sample_fhe_envelope(b"abc", b"soracloud-fhe-bound-bootstrap");
    let (_output, bootstrap_bound) = execute_soracloud_fhe_job_with_residual_bounds(
        &params,
        &evaluation_keys,
        &bootstrap_job,
        &[bootstrap_input],
        &[input_bound],
    )
    .expect_value();
    assert_eq!(
        bootstrap_bound,
        Some(
            bfv_bootstrap_key_refresh_output_residual_multiple_bound(
                &params,
                evaluation_keys.bootstrap_key.as_ref().expect_value(),
                input_bound,
                1
            )
            .expect_value()
        )
    );

    let (secret_key, public_key, relinearization_key) =
        keygen_from_seed(&params, b"soracloud-exact-bound-packed-keygen").expect_value();
    let half_rotation = u32::from(params.polynomial_degree) / 2;
    let automorphism_power =
        packed_left_rotation_galois_automorphism_power(&params, half_rotation).expect_value();
    let degree = usize::from(params.polynomial_degree);
    let input_slots = (0..degree)
        .map(|index| u64::try_from(index + 1).expect_value())
        .collect::<Vec<_>>();
    let packed_plaintext = encode_packed_plaintext_slots(&params, &input_slots).expect_value();
    let packed_input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_from_seed(
                &params,
                &public_key,
                &packed_plaintext,
                b"soracloud-exact-bound-packed-input",
            )
            .expect_value(),
        ],
    };
    let packed_evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: Vec::new(),
        galois_keys: vec![
            galois_key_from_seed(
                &params,
                &secret_key,
                automorphism_power,
                b"soracloud-exact-bound-packed-galois-key",
            )
            .expect_value(),
        ],
        bootstrap_key: None,
    };
    let mut packed_job = sample_fhe_job(Vec::new());
    packed_job.operation = FheJobOperationV1::RotateLeft;
    packed_job.rotation_steps = half_rotation;
    let expected_packed_bound = bfv_packed_rotate_left_output_residual_multiple_bound(
        &params,
        &packed_evaluation_keys.galois_keys,
        input_bound,
        packed_job.rotation_steps,
    )
    .expect_value();

    let (packed_output, packed_bound) = execute_soracloud_fhe_job_with_residual_bounds(
        &params,
        &packed_evaluation_keys,
        &packed_job,
        std::slice::from_ref(&packed_input),
        &[input_bound],
    )
    .expect_value();
    assert_eq!(packed_output.slots.len(), 1);
    let packed_plaintext = decrypt(&params, &secret_key, &packed_output.slots[0]).expect_value();
    let output_slots = decode_packed_plaintext_slots(&params, &packed_plaintext).expect_value();
    let mut expected_slots = input_slots;
    expected_slots.rotate_left(usize::try_from(half_rotation).expect_value());
    assert_eq!(output_slots, expected_slots);
    assert_eq!(packed_bound, Some(expected_packed_bound));
}

#[test]
fn soracloud_fhe_job_residual_metadata_rejects_over_capacity_add() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let capacity = u128::from(params.ciphertext_modulus / params.plaintext_modulus / 2);
    let lhs = sample_fhe_envelope(b"alice", b"soracloud-fhe-bound-cap-left");
    let rhs = sample_fhe_envelope(b"bob", b"soracloud-fhe-bound-cap-right");
    let job = sample_fhe_job(Vec::new());

    let err = execute_soracloud_fhe_job_with_residual_bounds(
        &params,
        &evaluation_keys,
        &job,
        &[lhs, rhs],
        &[capacity, 1],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "FHE add residual bound exceeded");
}

#[test]
fn soracloud_fhe_job_residual_metadata_rejects_bootstrap_count_above_key_capacity() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let input_bound = bfv_encrypted_zero_refresh_residual_multiple_bound(&params).expect_value();
    let input = sample_fhe_envelope(b"abc", b"soracloud-fhe-bound-bootstrap-capacity");
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = evaluation_keys
        .bootstrap_key
        .as_ref()
        .expect_value()
        .max_refresh_rounds
        .saturating_add(1);

    let err = execute_soracloud_fhe_job_with_residual_bounds(
        &params,
        &evaluation_keys,
        &job,
        &[input],
        &[input_bound],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "max_refresh_rounds");
}

#[test]
fn soracloud_fhe_job_residual_metadata_tracks_multiply_output() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let input_bound = bfv_encrypted_zero_refresh_residual_multiple_bound(&params).expect_value();
    let lhs = sample_fhe_envelope(b"\x02\x03", b"soracloud-fhe-bound-mul-left");
    let rhs = sample_fhe_envelope(b"\x04\x05", b"soracloud-fhe-bound-mul-right");
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Multiply;
    job.requested_multiplication_depth = 1;

    let (_output, output_bound) = execute_soracloud_fhe_job_with_residual_bounds(
        &params,
        &evaluation_keys,
        &job,
        &[lhs, rhs],
        &[input_bound, input_bound],
    )
    .expect_value();
    assert_eq!(
        output_bound,
        Some(
            bfv_multiply_output_residual_multiple_bound(
                &params,
                &evaluation_keys.relinearization_key,
                input_bound,
                input_bound,
            )
            .expect_value()
        )
    );
}

#[test]
fn soracloud_fhe_job_multiply_metadata_preflights_bounds_before_arity() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Multiply;

    let input = sample_fhe_envelope(b"\x02", b"soracloud-fhe-mul-bound-preflight");
    let residual_capacity = u128::from(params.ciphertext_modulus / params.plaintext_modulus / 2);
    let err = soracloud_fhe_job_output_residual_multiple_bound(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[residual_capacity + 1],
        None,
        None,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "FHE multiply residual bound exceeded");

    let input_bound = bfv_encrypted_zero_refresh_residual_multiple_bound(&params).expect_value();
    let err = soracloud_fhe_job_output_residual_multiple_bound(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        None,
        None,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "at least two input bounds");

    let (_secret_key, public_key, bounded_evaluation_keys, _transcript, _digest) =
        sample_registered_bounded_noise_bfv_material();
    let bounded_input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &[2],
                b"soracloud-bounded-mul-bound-preflight",
            )
            .expect_value(),
        ],
    };
    let err = soracloud_fhe_job_output_bounded_noise_bound(
        &params,
        &bounded_evaluation_keys,
        &job,
        std::slice::from_ref(&bounded_input),
        &[u128::MAX],
        None,
        None,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "FHE multiply bounded-noise bound exceeded");

    let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();
    let err = soracloud_fhe_job_output_bounded_noise_bound(
        &params,
        &bounded_evaluation_keys,
        &job,
        std::slice::from_ref(&bounded_input),
        &[fresh_bound],
        None,
        None,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "at least two input bounds");
}

#[test]
fn soracloud_multi_input_fold_rejects_malformed_late_operand() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let lhs = sample_fhe_envelope(&[1, 2], b"soracloud-fhe-late-bad-left");
    let rhs = sample_fhe_envelope(&[3, 4], b"soracloud-fhe-late-bad-middle");
    let mut malicious = sample_fhe_envelope(&[5, 6], b"soracloud-fhe-late-bad-right");
    malicious.slots[1].c1[0] = params.ciphertext_modulus;
    let job = sample_fhe_job(Vec::new());

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[lhs, rhs, malicious])
        .expect_error();
    assert_invalid_parameter_contains(err, "FHE add failed");
}

#[test]
fn soracloud_bootstrap_uses_refresh_key() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, relinearization_key) =
        keygen_from_seed(&params, b"soracloud-bootstrap-refresh-keygen").expect_value();
    let public_parameters = BfvIdentifierPublicParameters {
        parameters: params,
        public_key: public_key.clone(),
        max_input_bytes: 8,
    };
    let input =
        encrypt_identifier_from_seed(&public_parameters, b"abc", b"soracloud-bootstrap-input")
            .expect_value();
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: Vec::new(),
        galois_keys: Vec::new(),
        bootstrap_key: Some(
            bootstrap_key_from_seed(
                &params,
                &public_key,
                "bootstrap-refresh-key",
                b"soracloud-bootstrap-refresh-zero",
            )
            .expect_value(),
        ),
    };
    let job = FheJobSpecV1 {
        schema_version: iroha_data_model::soracloud::FHE_JOB_SPEC_VERSION_V1,
        job_id: "bootstrap-job".to_string(),
        policy_name: "analytics".parse().expect_value(),
        param_set: "bfv-default".parse().expect_value(),
        param_set_version: NonZeroU32::new(1).expect_value(),
        operation: FheJobOperationV1::Bootstrap,
        inputs: vec![sample_fhe_input_ref(
            "/state/private/input",
            &norito::to_bytes(&input).expect_value(),
        )],
        output_state_key: "/state/private/bootstrap-output".to_string(),
        requested_multiplication_depth: 0,
        rotation_steps: 0,
        bootstrap_count: 1,
    };

    let output =
        execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input.clone()]).expect_value();
    assert_ne!(output, input);
    let plaintext = decrypt_identifier(&public_parameters, &secret_key, &output).expect_value();
    assert_eq!(plaintext, b"abc");
}

#[test]
fn soracloud_bootstrap_rejects_missing_refresh_key() {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    evaluation_keys.bootstrap_key = None;
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let input = sample_fhe_envelope(b"abc", b"soracloud-bootstrap-missing-key");

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_error();
    assert_invalid_parameter_contains(err, "missing BFV bootstrap key");
}

#[test]
fn soracloud_bootstrap_rejects_refresh_count_above_key_capacity() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = evaluation_keys
        .bootstrap_key
        .as_ref()
        .expect_value()
        .max_refresh_rounds
        .saturating_add(1);
    let input = sample_fhe_envelope(b"abc", b"soracloud-bootstrap-over-capacity");

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_error();
    assert_invalid_parameter_contains(err, "max_refresh_rounds");
}

#[test]
fn soracloud_bootstrap_full_mode_rejects_multi_count_before_refresh_capacity() {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    let transcript = sample_full_bootstrap_bfv_refresh_transcript();
    install_full_bootstrap_material(
        &mut evaluation_keys,
        &params,
        &transcript.public_key,
        sample_full_bootstrap_material(&params),
    );
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 2;
    let input = sample_fhe_envelope(b"abc", b"soracloud-bootstrap-full-mode");

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_error();
    assert_invalid_parameter_contains(err, "bootstrap_count exactly 1");
}

#[test]
fn soracloud_bootstrap_full_material_requires_artifacts() {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    let transcript = sample_full_bootstrap_bfv_refresh_transcript();
    install_full_bootstrap_material(
        &mut evaluation_keys,
        &params,
        &transcript.public_key,
        sample_full_bootstrap_material(&params),
    );
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let input = sample_fhe_envelope(b"abc", b"soracloud-bootstrap-full-material");

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_error();
    assert_invalid_parameter_contains(err, "requires governed full-bootstrap circuit artifacts");
}

#[test]
fn soracloud_bootstrap_full_material_preflight_rejects_drift_and_bad_ciphertext() {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    let transcript = sample_full_bootstrap_bfv_refresh_transcript();
    install_full_bootstrap_material(
        &mut evaluation_keys,
        &params,
        &transcript.public_key,
        sample_full_bootstrap_material(&params),
    );
    evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material
        .as_mut()
        .expect_value()
        .parameter_digest = Hash::new(b"wrong-soracloud-bootstrap-parameter");
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let input = sample_fhe_envelope(b"abc", b"soracloud-bootstrap-full-material-drift");

    let err = execute_soracloud_fhe_job(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "parameter digest");
    let err = execute_soracloud_fhe_job_with_residual_bounds(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[1],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "parameter digest");

    evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material = Some(sample_full_bootstrap_material(&params));
    let err = execute_soracloud_fhe_job_with_residual_bounds(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[1],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires governed full-bootstrap circuit artifacts");
    let malformed_input = BfvIdentifierCiphertext {
        slots: vec![BfvCiphertext {
            c0: Vec::new(),
            c1: Vec::new(),
        }],
    };
    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[malformed_input])
        .expect_error();
    assert_invalid_parameter_contains(err, "ciphertext c0 length");
    let err = execute_soracloud_fhe_job_with_residual_bounds(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[u128::MAX],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "input residual bound");
}

type FullBootstrapRuntimeExecutor =
    fn(
        &BfvParameters,
        &BfvEvaluationKeyBundle,
        &FheJobSpecV1,
        &[BfvIdentifierCiphertext],
        &[u128],
        Option<&BfvFullBootstrapCircuitArtifactBundleV1>,
        Option<&BfvFullBootstrapReleaseAuditRuntimeContext<'_>>,
    ) -> Result<(BfvIdentifierCiphertext, Option<u128>), InstructionExecutionError>;

fn exercise_signed_full_bootstrap_artifact_runtime<AddGaloisKeys>(
    execute: FullBootstrapRuntimeExecutor,
    params: BfvParameters,
    mut evaluation_keys: BfvEvaluationKeyBundle,
    job: FheJobSpecV1,
    input: BfvIdentifierCiphertext,
    input_bound: u128,
    artifacts: BfvFullBootstrapCircuitArtifactBundleV1,
    add_galois_keys: AddGaloisKeys,
) where
    AddGaloisKeys: FnOnce(
        &mut BfvEvaluationKeyBundle,
        &BfvParameters,
        &BfvFullBootstrapCircuitMaterialV1,
        &BfvFullBootstrapCircuitArtifactBundleV1,
    ),
{
    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        None,
        None,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires full-bootstrap circuit artifacts");

    let mut drifted_artifacts = artifacts.clone();
    drifted_artifacts.accumulator = b"wrong-soracloud-full-bootstrap-accumulator".to_vec();
    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&drifted_artifacts),
        None,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "digest does not match");

    let mut role_swapped_evaluation_keys = evaluation_keys.clone();
    let mut role_swapped_artifacts = artifacts.clone();
    role_swapped_artifacts.sample_extraction_key =
        encode_bfv_full_bootstrap_circuit_artifact_payload_v1(
            &params,
            1,
            BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            b"role-swapped-soracloud-full-bootstrap-sample-extraction",
        )
        .expect_value();
    role_swapped_evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material
        .as_mut()
        .expect_value()
        .sample_extraction_key_digest = Hash::new(&role_swapped_artifacts.sample_extraction_key);
    let err = execute(
        &params,
        &role_swapped_evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&role_swapped_artifacts),
        None,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "role");

    for (role, stale_domain) in [
        (
            BfvFullBootstrapCircuitArtifactRoleV1::ProverKey,
            b"stale-soracloud-full-bootstrap-runtime-prover-key-commitment".as_slice(),
        ),
        (
            BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            b"stale-soracloud-full-bootstrap-runtime-verifier-key-commitment".as_slice(),
        ),
    ] {
        let mut stale_artifacts = artifacts.clone();
        let stale_source_artifact = match role {
            BfvFullBootstrapCircuitArtifactRoleV1::ProverKey => &artifacts.prover_key,
            BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey => &artifacts.verifier_key,
            _ => unreachable!("only proof-key roles are covered"),
        };
        let (stale_artifact, proof_key_pair_commitment) =
            full_bootstrap_proof_key_artifact_with_stale_material_commitment(
                &params,
                role,
                stale_source_artifact,
                stale_domain,
            );
        let stale_artifact_digest = Hash::new(&stale_artifact);
        let mut stale_evaluation_keys = evaluation_keys.clone();
        let stale_material = stale_evaluation_keys
            .bootstrap_key
            .as_mut()
            .expect_value()
            .full_bootstrap_material
            .as_mut()
            .expect_value();
        stale_material.proof_key_pair_commitment = proof_key_pair_commitment;
        match role {
            BfvFullBootstrapCircuitArtifactRoleV1::ProverKey => {
                stale_artifacts.prover_key = stale_artifact;
                stale_material.prover_key_digest = stale_artifact_digest;
            }
            BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey => {
                stale_artifacts.verifier_key = stale_artifact;
                stale_material.verifier_key_digest = stale_artifact_digest;
            }
            _ => unreachable!("only proof-key roles are covered"),
        }
        let err = execute(
            &params,
            &stale_evaluation_keys,
            &job,
            std::slice::from_ref(&input),
            &[input_bound],
            Some(&stale_artifacts),
            None,
        )
        .expect_error();
        assert_invalid_parameter_contains(err, "key material commitment");
    }

    let reviewer_key_pair = checked_keypair();
    let (release_audit_package, release_audit_package_digest) =
        sample_full_bootstrap_release_audit_package_and_digest(
            &params,
            &evaluation_keys,
            &artifacts,
            &reviewer_key_pair,
        );
    let release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
        package: &release_audit_package,
        expected_package_digest: release_audit_package_digest,
        trusted_reviewer_id: "sora-zk-audit-wg-2026",
        trusted_reviewer_public_key: reviewer_key_pair.public_key(),
    };

    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&artifacts),
        None,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "release audit package context");

    let stale_digest_release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
        package: &release_audit_package,
        expected_package_digest: Hash::new(
            b"stale-soracloud-exact-full-bootstrap-runtime-release-audit-digest",
        ),
        trusted_reviewer_id: "sora-zk-audit-wg-2026",
        trusted_reviewer_public_key: reviewer_key_pair.public_key(),
    };
    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&artifacts),
        Some(&stale_digest_release_audit),
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "release audit package");
    assert_invalid_parameter_contains(err, "digest mismatch");

    for (sentinel_digest, expected) in [
        (Hash::prehashed([0_u8; Hash::LENGTH]), "zero hash"),
        (
            Hash::new(b"not production ready"),
            "placeholder full-bootstrap digest",
        ),
        (
            Hash::new(b"governed material digest before placeholder: template"),
            "placeholder full-bootstrap digest",
        ),
        (
            Hash::new(
                [
                    b" \n\t".as_slice(),
                    b"governed material digest before placeholder: ".as_slice(),
                    b"template".as_slice(),
                ]
                .concat(),
            ),
            "placeholder full-bootstrap digest",
        ),
    ] {
        let sentinel_digest_release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
            package: &release_audit_package,
            expected_package_digest: sentinel_digest,
            trusted_reviewer_id: "sora-zk-audit-wg-2026",
            trusted_reviewer_public_key: reviewer_key_pair.public_key(),
        };
        let err = execute(
            &params,
            &evaluation_keys,
            &job,
            std::slice::from_ref(&input),
            &[input_bound],
            Some(&artifacts),
            Some(&sentinel_digest_release_audit),
        )
        .expect_error();
        assert_invalid_parameter_contains(err.clone(), "caller-pinned package digest");
        assert_invalid_parameter_contains(err, expected);
    }

    for (aliased_digest, expected) in
        release_audit_package_digest_alias_cases(&release_audit_package)
    {
        let aliased_digest_release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
            package: &release_audit_package,
            expected_package_digest: aliased_digest,
            trusted_reviewer_id: "sora-zk-audit-wg-2026",
            trusted_reviewer_public_key: reviewer_key_pair.public_key(),
        };
        let err = execute(
            &params,
            &evaluation_keys,
            &job,
            std::slice::from_ref(&input),
            &[input_bound],
            Some(&artifacts),
            Some(&aliased_digest_release_audit),
        )
        .expect_error();
        assert_invalid_parameter_contains(err.clone(), "caller-pinned package digest");
        assert_invalid_parameter_contains(err, expected);
    }

    let wrong_reviewer_id_release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
        package: &release_audit_package,
        expected_package_digest: release_audit_package_digest,
        trusted_reviewer_id: "sora-zk-audit-wg-2026-untrusted-runtime",
        trusted_reviewer_public_key: reviewer_key_pair.public_key(),
    };
    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&artifacts),
        Some(&wrong_reviewer_id_release_audit),
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "release audit signoff reviewer id");
    assert_invalid_parameter_contains(err, "trusted reviewer");

    let placeholder_reviewer_id_release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
        package: &release_audit_package,
        expected_package_digest: release_audit_package_digest,
        trusted_reviewer_id: "not-production-ready-reviewer",
        trusted_reviewer_public_key: reviewer_key_pair.public_key(),
    };
    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&artifacts),
        Some(&placeholder_reviewer_id_release_audit),
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "reviewer id");
    assert_invalid_parameter_contains(err, "placeholder");

    let other_reviewer_key_pair = checked_keypair();
    let wrong_reviewer_key_release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
        package: &release_audit_package,
        expected_package_digest: release_audit_package_digest,
        trusted_reviewer_id: "sora-zk-audit-wg-2026",
        trusted_reviewer_public_key: other_reviewer_key_pair.public_key(),
    };
    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&artifacts),
        Some(&wrong_reviewer_key_release_audit),
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "release audit signoff reviewer public key");
    assert_invalid_parameter_contains(err, "trusted reviewer");

    let non_ed25519_reviewer_key_pair =
        KeyPair::try_from_seed(vec![0x54; 32], iroha_crypto::Algorithm::BlsNormal).expect_value();
    let non_ed25519_reviewer_key_release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
        package: &release_audit_package,
        expected_package_digest: release_audit_package_digest,
        trusted_reviewer_id: "sora-zk-audit-wg-2026",
        trusted_reviewer_public_key: non_ed25519_reviewer_key_pair.public_key(),
    };
    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&artifacts),
        Some(&non_ed25519_reviewer_key_release_audit),
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "trusted reviewer public key");
    assert_invalid_parameter_contains(err, "Ed25519");

    let mut report_tamper_package = release_audit_package.clone();
    report_tamper_package
        .audit_report_bytes
        .extend_from_slice(b"; exact runtime report byte tamper after signing");
    let report_tamper_release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
        package: &report_tamper_package,
        expected_package_digest: release_audit_package_digest,
        trusted_reviewer_id: "sora-zk-audit-wg-2026",
        trusted_reviewer_public_key: reviewer_key_pair.public_key(),
    };
    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&artifacts),
        Some(&report_tamper_release_audit),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "release audit report bytes digest mismatch");

    let mut archive_tamper_package = release_audit_package.clone();
    archive_tamper_package
        .audit_evidence_archive_bytes
        .extend_from_slice(b"; exact runtime archive byte tamper after signing");
    let archive_tamper_release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
        package: &archive_tamper_package,
        expected_package_digest: release_audit_package_digest,
        trusted_reviewer_id: "sora-zk-audit-wg-2026",
        trusted_reviewer_public_key: reviewer_key_pair.public_key(),
    };
    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&artifacts),
        Some(&archive_tamper_release_audit),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "release audit evidence archive bytes digest mismatch");

    let governed_material = evaluation_keys
        .bootstrap_key
        .as_ref()
        .and_then(|key| key.full_bootstrap_material.as_ref())
        .expect_value();
    let machine_generated_package =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_package_for_artifacts_v1(
            &params,
            governed_material,
            &artifacts,
            "sora-zk-audit-wg-2026",
            reviewer_key_pair.private_key(),
        )
        .expect_value();
    let machine_generated_package_digest =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_package_digest_v1(
            &machine_generated_package,
        )
        .expect_value();
    let machine_generated_release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
        package: &machine_generated_package,
        expected_package_digest: machine_generated_package_digest,
        trusted_reviewer_id: "sora-zk-audit-wg-2026",
        trusted_reviewer_public_key: reviewer_key_pair.public_key(),
    };
    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&artifacts),
        Some(&machine_generated_release_audit),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "machine-generated");

    let err = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&artifacts),
        Some(&release_audit),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "missing BFV Galois key");

    let material = governed_material.to_owned();
    add_galois_keys(&mut evaluation_keys, &params, &material, &artifacts);
    let (output, _output_bound) = execute(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        Some(&artifacts),
        Some(&release_audit),
    )
    .expect_value();
    assert_eq!(output.slots.len(), input.slots.len());
}

#[test]
fn soracloud_bootstrap_full_material_requires_signed_artifact_bundle_on_runtime_path() {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    let transcript = sample_full_bootstrap_bfv_refresh_transcript();
    let (material, artifacts) = sample_full_bootstrap_material_and_artifacts(&params);
    install_full_bootstrap_material(
        &mut evaluation_keys,
        &params,
        &transcript.public_key,
        material,
    );
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let input = sample_fhe_envelope(b"abc", b"soracloud-bootstrap-full-artifacts");

    exercise_signed_full_bootstrap_artifact_runtime(
        execute_soracloud_fhe_job_with_residual_bounds_and_full_bootstrap_artifacts,
        params,
        evaluation_keys,
        job,
        input,
        1,
        artifacts,
        |evaluation_keys, params, material, artifacts| {
            add_full_bootstrap_blind_rotation_galois_keys(
                evaluation_keys,
                params,
                material,
                artifacts,
            );
        },
    );
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_full_bootstrap_runtime_requires_policy_pinned_release_audit() {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    let (material, artifacts) = sample_full_bootstrap_material_and_artifacts(&params);
    let transcript = sample_full_bootstrap_bfv_refresh_transcript();
    install_full_bootstrap_material(
        &mut evaluation_keys,
        &params,
        &transcript.public_key,
        material,
    );
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest = Some(Hash::new(
        b"soracloud-full-bootstrap-runtime-material-proof-statement",
    ));

    let mut missing_material_evaluation_keys = evaluation_keys.clone();
    missing_material_evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material = None;
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &missing_material_evaluation_keys,
        &job,
        Some(&artifacts),
        &policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires governed material");

    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        None,
        &policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires circuit artifacts");

    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires release audit package");

    let reviewer_key_pair = checked_keypair();
    let (release_audit_package, release_audit_package_digest) =
        sample_full_bootstrap_release_audit_package_and_digest(
            &params,
            &evaluation_keys,
            &artifacts,
            &reviewer_key_pair,
        );
    policy.full_bootstrap_release_audit_package = Some(release_audit_package.clone());
    policy.full_bootstrap_release_audit_package_digest = Some(release_audit_package_digest);
    policy.full_bootstrap_release_audit_trusted_reviewer_id =
        Some("sora-zk-audit-wg-2026".to_owned());
    policy.full_bootstrap_release_audit_trusted_reviewer_public_key =
        Some(reviewer_key_pair.public_key().clone());

    let context = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &policy,
    )
    .expect_value()
    .expect_value();
    assert_eq!(
        context.expected_package_digest,
        release_audit_package_digest
    );

    let complete_policy = policy.clone();

    let governed_material = evaluation_keys
        .bootstrap_key
        .as_ref()
        .and_then(|key| key.full_bootstrap_material.as_ref())
        .expect_value();
    let machine_generated_package =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_package_for_artifacts_v1(
            &params,
            governed_material,
            &artifacts,
            "sora-zk-audit-wg-2026",
            reviewer_key_pair.private_key(),
        )
        .expect_value();
    let machine_generated_package_digest =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_package_digest_v1(
            &machine_generated_package,
        )
        .expect_value();
    let mut machine_generated_policy = complete_policy.clone();
    machine_generated_policy.full_bootstrap_release_audit_package = Some(machine_generated_package);
    machine_generated_policy.full_bootstrap_release_audit_package_digest =
        Some(machine_generated_package_digest);
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &machine_generated_policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "release audit package failed validation");
    assert_invalid_parameter_contains(err, "machine-generated");

    let mut missing_digest_policy = complete_policy.clone();
    missing_digest_policy.full_bootstrap_release_audit_package_digest = None;
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &missing_digest_policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires release audit package digest");

    let mut missing_reviewer_id_policy = complete_policy.clone();
    missing_reviewer_id_policy.full_bootstrap_release_audit_trusted_reviewer_id = None;
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &missing_reviewer_id_policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires trusted release audit reviewer id");

    let mut missing_reviewer_key_policy = complete_policy.clone();
    missing_reviewer_key_policy.full_bootstrap_release_audit_trusted_reviewer_public_key = None;
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &missing_reviewer_key_policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires trusted release audit reviewer public key");

    let mut placeholder_reviewer_id_policy = complete_policy.clone();
    placeholder_reviewer_id_policy.full_bootstrap_release_audit_trusted_reviewer_id =
        Some("not-production-ready-reviewer".to_owned());
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &placeholder_reviewer_id_policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(
        err.clone(),
        "trusted release audit reviewer id failed validation",
    );
    assert_invalid_parameter_contains(err, "placeholder");

    let mut separator_reviewer_id_policy = complete_policy.clone();
    separator_reviewer_id_policy.full_bootstrap_release_audit_trusted_reviewer_id =
        Some("sora-zk-audit-wg-2026;reviewer-id=other".to_owned());
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &separator_reviewer_id_policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(
        err.clone(),
        "trusted release audit reviewer id failed validation",
    );
    assert_invalid_parameter_contains(err, "marker token separators");

    let non_ed25519_reviewer_key_pair =
        KeyPair::try_from_seed(vec![0x53; 32], iroha_crypto::Algorithm::BlsNormal).expect_value();
    let mut non_ed25519_reviewer_key_policy = complete_policy.clone();
    non_ed25519_reviewer_key_policy.full_bootstrap_release_audit_trusted_reviewer_public_key =
        Some(non_ed25519_reviewer_key_pair.public_key().clone());
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &non_ed25519_reviewer_key_policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(
        err.clone(),
        "trusted release audit reviewer public key failed validation",
    );
    assert_invalid_parameter_contains(err, "Ed25519");

    let mut wrong_reviewer_id_policy = complete_policy.clone();
    wrong_reviewer_id_policy.full_bootstrap_release_audit_trusted_reviewer_id =
        Some("sora-zk-audit-wg-2026-untrusted-runtime".to_owned());
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &wrong_reviewer_id_policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "release audit package failed validation");
    assert_invalid_parameter_contains(err, "reviewer id");

    let other_reviewer_key_pair = checked_keypair();
    let mut wrong_reviewer_key_policy = complete_policy.clone();
    wrong_reviewer_key_policy.full_bootstrap_release_audit_trusted_reviewer_public_key =
        Some(other_reviewer_key_pair.public_key().clone());
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &wrong_reviewer_key_policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "release audit package failed validation");
    assert_invalid_parameter_contains(err, "reviewer public key");

    policy = complete_policy.clone();
    policy.full_bootstrap_release_audit_package_digest = Some(Hash::new(
        b"stale-soracloud-full-bootstrap-runtime-release-audit-digest",
    ));
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "release audit package failed validation");
    assert_invalid_parameter_contains(err, "digest mismatch");

    for (aliased_digest, expected) in
        release_audit_package_digest_alias_cases(&release_audit_package)
    {
        let mut aliased_digest_policy = complete_policy.clone();
        aliased_digest_policy.full_bootstrap_release_audit_package_digest = Some(aliased_digest);
        let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
            &params,
            &evaluation_keys,
            &job,
            Some(&artifacts),
            &aliased_digest_policy,
        )
        .expect_error();
        assert_invalid_parameter_contains(err.clone(), "release audit package failed validation");
        assert_invalid_parameter_contains(err.clone(), "caller-pinned package digest");
        assert_invalid_parameter_contains(err, expected);
    }

    let mut report_tamper_policy = complete_policy.clone();
    let mut report_tamper_package = release_audit_package.clone();
    report_tamper_package
        .audit_report_bytes
        .extend_from_slice(b"; runtime report byte tamper after signing");
    report_tamper_policy.full_bootstrap_release_audit_package = Some(report_tamper_package);
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &report_tamper_policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "release audit package failed validation");
    assert_invalid_parameter_contains(err, "release audit report bytes digest mismatch");

    let mut archive_tamper_policy = complete_policy.clone();
    let mut archive_tamper_package = release_audit_package.clone();
    archive_tamper_package
        .audit_evidence_archive_bytes
        .extend_from_slice(b"; runtime archive byte tamper after signing");
    archive_tamper_policy.full_bootstrap_release_audit_package = Some(archive_tamper_package);
    let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
        &params,
        &evaluation_keys,
        &job,
        Some(&artifacts),
        &archive_tamper_policy,
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "release audit package failed validation");
    assert_invalid_parameter_contains(err, "release audit evidence archive bytes digest mismatch");

    for (label, placeholder_digest) in [
        ("direct", Hash::new(b"not production ready")),
        (
            "delayed",
            Hash::new(b"governed material digest before placeholder: template"),
        ),
        (
            "leading-whitespace delayed",
            Hash::new(
                [
                    b" \n\t".as_slice(),
                    b"governed material digest before placeholder: ".as_slice(),
                    b"template".as_slice(),
                ]
                .concat(),
            ),
        ),
    ] {
        let mut placeholder_digest_policy = complete_policy.clone();
        placeholder_digest_policy.full_bootstrap_release_audit_package_digest =
            Some(placeholder_digest);
        let err = soracloud_fhe_full_bootstrap_release_audit_runtime_context(
            &params,
            &evaluation_keys,
            &job,
            Some(&artifacts),
            &placeholder_digest_policy,
        );
        let err = match err {
            Ok(_) => panic!(
                "{label} placeholder policy-pinned release audit digest must fail runtime preflight"
            ),
            Err(err) => err,
        };
        assert_invalid_parameter_contains(err.clone(), "release audit package failed validation");
        assert_invalid_parameter_contains(err, "placeholder full-bootstrap digest");
    }
}

#[test]
fn soracloud_bounded_bootstrap_full_material_requires_signed_artifact_bundle_on_runtime_path() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, mut evaluation_keys, _transcript, _digest) =
        sample_registered_bounded_noise_bfv_material();
    let artifacts =
        sample_full_bootstrap_bounded_noise_circuit_artifacts_for_secret(&params, &secret_key);
    let material = sample_full_bootstrap_material_for_artifacts(&params, &artifacts);
    install_full_bootstrap_material(&mut evaluation_keys, &params, &public_key, material);
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &[11],
                b"soracloud-bounded-bootstrap-full-artifacts",
            )
            .expect_value(),
        ],
    };
    let input_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();

    exercise_signed_full_bootstrap_artifact_runtime(
        execute_soracloud_fhe_job_with_bounded_noise_bounds_and_full_bootstrap_artifacts,
        params,
        evaluation_keys,
        job,
        input,
        input_bound,
        artifacts,
        |evaluation_keys, params, material, artifacts| {
            add_full_bootstrap_blind_rotation_bounded_galois_keys(
                evaluation_keys,
                params,
                &secret_key,
                material,
                artifacts,
            );
        },
    );
}

#[test]
fn soracloud_refresh_only_runtime_rejects_full_bootstrap_artifact_attachment() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let input = sample_fhe_envelope(b"abc", b"soracloud-refresh-artifact-drift");
    let artifacts = sample_full_bootstrap_circuit_artifacts(&params);

    let err = execute_soracloud_fhe_job_with_residual_bounds_and_full_bootstrap_artifacts(
        &params,
        &evaluation_keys,
        &job,
        std::slice::from_ref(&input),
        &[1],
        Some(&artifacts),
        None,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "only accepted for full-bootstrap operations");
}
