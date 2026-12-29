#[cfg(feature = "zk-stark")]
#[test]
fn register_vk_accepts_soracloud_fhe_stark_verifier_payload_at_production_floor() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let mut stx = state_block.transaction();
    for profile in soracloud_fhe_stark_vk_test_profiles() {
        let (id, record) = soracloud_fhe_stark_vk_with_n_log2(
            profile,
            crate::zk_stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
        );

        execute_register_vk(&mut stx, id.clone(), record).unwrap_or_else(|err| {
            panic!(
                "canonical Soracloud {} STARK verifier should register: {err:?}",
                profile.label
            )
        });
        let stored = stx.world.verifying_keys.get(&id).unwrap();
        assert_eq!(stored.circuit_id, profile.circuit_id);
        assert_eq!(stored.status, ConfidentialStatus::Active);
        assert!(stored.key.is_some());
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn registered_and_soracloud_stark_vks_reject_alternate_norito_layout() {
    let test_profile = soracloud_fhe_stark_vk_test_profiles()[0];
    let verifier_profile = SORACLOUD_FHE_STARK_VERIFIER_PROFILES
        .iter()
        .copied()
        .find(|profile| profile.circuit_id == test_profile.circuit_id)
        .unwrap();
    let canonical_vk = soracloud_fhe_stark_vk_box_for_test(
        test_profile,
        crate::zk_stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
        crate::zk_stark::STARK_FRI_CONSENSUS_MIN_BLOWUP_LOG2,
        crate::zk_stark::STARK_FRI_CONSENSUS_MIN_QUERIES,
    );
    validate_soracloud_fhe_stark_verifying_key_payload(verifier_profile, &canonical_vk).unwrap();
    let payload: crate::zk_stark::StarkFriVerifyingKeyV1 =
        norito::decode_canonical(&canonical_vk.bytes).unwrap();
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate_bytes = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&payload).unwrap()
    };
    assert_ne!(alternate_bytes, canonical_vk.bytes);
    norito::decode_from_bytes::<crate::zk_stark::StarkFriVerifyingKeyV1>(&alternate_bytes).unwrap();
    let alternate_vk = VerifyingKeyBox::new("stark/fri/sha256-goldilocks".into(), alternate_bytes);
    let direct_error =
        validate_soracloud_fhe_stark_verifying_key_payload(verifier_profile, &alternate_vk)
            .unwrap_err();
    assert!(
        format!("{direct_error:?}").contains("invalid STARK payload"),
        "unexpected Soracloud alternate-layout rejection: {direct_error:?}"
    );

    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let mut stx = state_block.transaction();
    let id = soracloud_fhe_stark_vk_id(test_profile);
    let mut record = soracloud_fhe_stark_vk_record(test_profile, u32::from(test_profile.version));
    attach_soracloud_fhe_stark_vk_box(&mut record, alternate_vk);
    let error = execute_register_vk(&mut stx, id, record).unwrap_err();
    assert_validation_contains(error, "invalid STARK verifying key payload");
}

#[cfg(feature = "zk-stark")]
#[test]
fn register_vk_rejects_soracloud_fhe_stark_verifier_payload_below_production_floor() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let mut stx = state_block.transaction();
    for profile in soracloud_fhe_stark_vk_test_profiles() {
        let weak_n_log2 = crate::zk_stark::STARK_FRI_CONSENSUS_MIN_N_LOG2 - 1;
        let (id, record) = soracloud_fhe_stark_vk_with_n_log2(profile, weak_n_log2);

        let err = match execute_register_vk(&mut stx, id, record) {
            Ok(()) => panic!(
                "Soracloud {} weak STARK verifier must fail cleanly",
                profile.label
            ),
            Err(err) => err,
        };
        let msg = smart_contract_error_message(err);
        assert!(
            msg.contains("below consensus floor"),
            "unexpected msg for {}: {msg}",
            profile.label
        );
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn update_vk_rejects_soracloud_fhe_stark_verifier_payload_below_production_floor() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let profile = soracloud_fhe_stark_vk_test_profiles()[3];
    let id = soracloud_fhe_stark_vk_id(profile);
    let old_record = soracloud_fhe_stark_vk_record(profile, 0);
    let mut seed_stx = state_block.transaction();
    seed_soracloud_fhe_stark_vk(&mut seed_stx, id.clone(), old_record);
    seed_stx.apply();

    let weak_n_log2 = crate::zk_stark::STARK_FRI_CONSENSUS_MIN_N_LOG2 - 1;
    let (_, new_record) = soracloud_fhe_stark_vk_with_n_log2(profile, weak_n_log2);

    let mut stx = state_block.transaction();
    let err = execute_update_vk(&mut stx, id, new_record).unwrap_err();
    assert_validation_contains(err, "below consensus floor");
}

#[test]
fn register_vk_requires_gas_schedule() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let mut stx = state_block.transaction();
    let id = VerifyingKeyId::new("halo2/ipa", "vk_missing_gas");
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![1, 2, 3]);
    let mut rec = active_halo2_vk_record(1, TEST_HALO2_CIRCUIT_ID, [0x61; 32], vk_box);
    rec.gas_schedule_id = None;
    let err = execute_register_vk(&mut stx, id, rec).unwrap_err();
    let msg = smart_contract_error_message(err);
    assert!(msg.contains("gas_schedule_id"), "unexpected msg: {msg}");
}

#[test]
fn register_vk_rejects_inline_key_length_mismatch() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let mut stx = state_block.transaction();
    let id = VerifyingKeyId::new("halo2/ipa", "vk_bad_len");
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![1, 2, 3]);
    let mut rec = active_halo2_vk_record(1, TEST_HALO2_CIRCUIT_ID, [0x62; 32], vk_box);
    rec.vk_len = 4;
    let err = execute_register_vk(&mut stx, id, rec).unwrap_err();
    let msg = smart_contract_error_message(err);
    assert!(msg.contains("vk_len"), "unexpected msg: {msg}");
}

#[test]
fn register_vk_rejects_cross_engine_backend_tag() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let mut stx = state_block.transaction();
    let id = VerifyingKeyId::new("halo2/ipa", "vk_bad_backend");
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![1, 2, 3]);
    let mut rec = active_halo2_vk_record(1, TEST_HALO2_CIRCUIT_ID, [0x41; 32], vk_box);
    rec.backend = BackendTag::Stark;
    rec.curve = "goldilocks".to_owned();
    let err = execute_register_vk(&mut stx, id, rec).unwrap_err();
    assert_validation_contains(err, "must target stark/fri");
}

#[test]
fn register_vk_reserves_every_active_and_retired_privacy_circuit_label() {
    fn halo2_record(circuit_id: String) -> VerifyingKeyRecord {
        let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![1, 2, 3]);
        let mut record = VerifyingKeyRecord::new_with_owner(
            1,
            circuit_id,
            None,
            "test",
            BackendTag::Halo2IpaPasta,
            "pallas",
            [0x6D; 32],
            hash_vk(&vk_box),
        );
        record.vk_len = 3;
        record.status = ConfidentialStatus::Active;
        record.key = Some(vk_box);
        record.gas_schedule_id = Some("halo2_default".into());
        record
    }

    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    for (label_index, label) in PrivacyProtocolIdV1::ALL
        .into_iter()
        .map(PrivacyProtocolIdV1::canonical_label)
        .chain(PRIVACY_RETIRED_PROTOCOL_LABELS_V1)
        .enumerate()
    {
        for (variant_index, circuit_id) in [
            label.to_owned(),
            format!("halo2/ipa::{label}"),
            format!("stark/fri/sha256-goldilocks:{label}"),
            format!("generic/namespace/{label}"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut stx = state_block.transaction();
            let id = VerifyingKeyId::new(
                "halo2/ipa",
                format!("vk_privacy_reserved_{label_index}_{variant_index}"),
            );
            let error = execute_register_vk(&mut stx, id.clone(), halo2_record(circuit_id.clone()))
                .unwrap_err();
            assert_validation_contains(error, "reserved privacy protocol label");
            assert!(stx.world.verifying_keys.get(&id).is_none());
        }

        for (variant_index, circuit_id) in [
            format!(" {label}"),
            format!("{label} "),
            label.to_ascii_uppercase(),
        ]
        .into_iter()
        .enumerate()
        {
            let mut stx = state_block.transaction();
            let id = VerifyingKeyId::new(
                "halo2/ipa",
                format!("vk_privacy_non_portable_{label_index}_{variant_index}"),
            );
            let error = execute_register_vk(&mut stx, id.clone(), halo2_record(circuit_id.clone()))
                .unwrap_err();
            assert_validation_contains(error, "bounded portable identifier");
            assert!(stx.world.verifying_keys.get(&id).is_none());
        }

        for (variant_index, circuit_id) in [format!("generic-{label}"), format!("{label}-generic")]
            .into_iter()
            .enumerate()
        {
            let mut stx = state_block.transaction();
            let id = VerifyingKeyId::new(
                "halo2/ipa",
                format!("vk_privacy_near_miss_{label_index}_{variant_index}"),
            );
            let error = execute_register_vk(&mut stx, id.clone(), halo2_record(circuit_id.clone()))
                .unwrap_err();
            assert_validation_contains(error, "production circuit registry");
            assert!(stx.world.verifying_keys.get(&id).is_none());
        }
    }
}

#[test]
fn register_vk_rejects_non_production_backend_label_matrix() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);
    for (index, backend) in UNSUPPORTED_PROTOCOL_BACKEND_LABELS
        .iter()
        .copied()
        .enumerate()
    {
        let mut stx = state_block.transaction();
        let expected = if crate::zk::is_trusted_setup_backend_label(backend) {
            "trusted-setup verifying key backends"
        } else {
            "unsupported verifying key backends"
        };
        assert_vk_registration_rejected(
            &mut stx,
            VerifyingKeyId::new(backend, format!("vk_pending_label_{index}")),
            active_generic_vk_record(backend, "unsupported-protocol-circuit", 0x6C),
            "protocol name must not be accepted as a verifier engine",
            expected,
        );
    }
    for (labels, id_prefix, circuit, fill, expectation, expected) in [
        (
            PRODUCTION_CLAIM_VERIFIER_LABELS,
            "vk_production_claim",
            "claimed-production-circuit",
            0x7B,
            "production-claim verifier label must be rejected",
            "production-claim verifying key backends",
        ),
        (
            &[
                "halo2/kzg",
                "halo2/kzg/tiny-add",
                "halo2/ipa:kzg",
                "halo2/ipa:KZG",
                "halo2/ipa: KZG",
                "halo2/pasta/ipa:kzg",
                "halo2/ipa:bn254",
                "halo2/pasta/kzg/tiny-add",
                "halo2/bls12_381/tiny-add",
            ],
            "vk_trusted_setup",
            "trusted-setup-circuit",
            0x71,
            "trusted-setup Halo2 label must be rejected",
            "trusted-setup verifying key backends",
        ),
        (
            &[
                "debug/halo2/ipa",
                "halo2/mock",
                "halo2/debug",
                "halo2/ipa:mock-proof",
                "halo2/ipa:Mock-Proof",
                "stark/fri/debug",
                "stark/fri/Debug",
                "stark/fri/mock",
            ],
            "vk_developer_only",
            "developer-only-circuit",
            0x72,
            "developer-only verifier label must be rejected",
            "developer-only verifying key backends",
        ),
        (
            &[
                " halo2/ipa",
                "halo2/ipa ",
                "halo2/ipa\n",
                "halo2/ipa\0",
                "../halo2/ipa",
                "halo2/ipa/../tiny-add",
                "halo2/unknown-native-v1",
                "halo2/ipa:unknown-native-v1",
                "stark/unknown-native-v1",
                " stark/fri/sha256-goldilocks",
                "stark/fri/sha256-goldilocks ",
                "stark/fri/sha256-goldilocks\0",
                "../stark/fri",
            ],
            "vk_unsupported",
            "unsupported-circuit",
            0x73,
            "unsupported verifier label must be rejected",
            "unsupported verifying key backends",
        ),
        (
            &[
                "stark/fri/kzg",
                "stark/fri/KZG",
                "stark/fri/ KZG",
                "stark/fri/bn254",
                "stark/fri/BN254",
                "stark/fri/bls12_381",
            ],
            "vk_trusted_setup_stark",
            "trusted-setup-circuit",
            0x74,
            "trusted-setup STARK label must be rejected",
            "trusted-setup verifying key backends",
        ),
    ] {
        for (index, backend) in labels.iter().copied().enumerate() {
            let mut stx = state_block.transaction();
            assert_vk_registration_rejected(
                &mut stx,
                VerifyingKeyId::new(backend, format!("{id_prefix}_{index}")),
                active_generic_vk_record(backend, circuit, fill),
                expectation,
                expected,
            );
        }
    }
}

#[test]
fn register_vk_rejects_mixed_case_stark_curve() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let mut stx = state_block.transaction();
    let backend = "stark/fri/sha256-goldilocks";
    let id = VerifyingKeyId::new(backend, "vk_stark_mixed_case_curve");
    let vk_box = VerifyingKeyBox::new(backend.into(), vec![1, 2, 3]);
    let rec = active_stark_vk_record(
        1,
        "stark/fri/sha256-goldilocks:curve-test",
        "GoLdIlOcKs",
        [0x42; 32],
        vk_box,
    );
    let err = execute_register_vk(&mut stx, id, rec).unwrap_err();
    assert_validation_contains(err, "verifying key curve must be \"goldilocks\"");
}

#[test]
fn register_consensus_key_enforces_policy() {
    let state = state_with_default_runtime(World::default());

    let block = new_dummy_block_non_genesis();
    let mut state_block = state.block(block.as_ref().header());
    let params = {
        let mut stx = state_block.transaction();
        bootstrap_alice_account(&mut stx);
        grant_manage_consensus_keys(&mut stx);
        let params = stx.world.parameters.get().sumeragi.clone();
        assert!(
            params
                .key_allowed_algorithms
                .contains(&Algorithm::BlsNormal),
            "default consensus key allow-list should include BLS-Normal"
        );
        stx.apply();
        params
    };

    let kp = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let hsm = test_hsm_binding("pkcs11", "validator/0", Some(1));
    let make_record = |activation_height| {
        pending_validator_key_record(
            "validator-primary",
            &kp,
            activation_height,
            Some(hsm.clone()),
            None,
        )
    };
    // Lead-time violation should be rejected.
    {
        let mut stx = state_block.transaction();
        let (id, bad_record) = make_record(stx.block_height());
        let err = execute_register_consensus_key(&mut stx, id.clone(), bad_record).unwrap_err();
        assert_validation_contains(err, "lead-time");
    }

    // Valid registration succeeds.
    {
        let mut stx = state_block.transaction();
        let (id, ok_record) = make_record(
            stx.block_height()
                .saturating_add(params.key_activation_lead_blocks),
        );
        execute_register_consensus_key(&mut stx, id.clone(), ok_record.clone()).unwrap();
        let stored = stx.world.consensus_keys.get(&id).unwrap();
        assert_eq!(stored.status, ok_record.status);
        assert!(
            stx.world
                .consensus_keys_by_pk
                .get(&ok_record.public_key.to_string())
                .is_some()
        );
    }
}

#[derive(Clone, Copy, Debug)]
enum ConsensusRegistrationOutcome {
    Success,
    Contains(&'static str),
    Exact(&'static str),
}

type ConsensusRegistrationCase = (
    &'static str,
    bool,
    &'static [Algorithm],
    &'static [&'static str],
    Algorithm,
    Option<&'static str>,
    ConsensusRegistrationOutcome,
);

fn sumeragi_key_policy(
    require_hsm: bool,
    algorithms: &[Algorithm],
    providers: &[&str],
) -> SumeragiPolicyConfig {
    SumeragiPolicyConfig {
        key_require_hsm: require_hsm,
        key_activation_lead_blocks:
            iroha_config::parameters::defaults::sumeragi::KEY_ACTIVATION_LEAD_BLOCKS,
        key_overlap_grace_blocks:
            iroha_config::parameters::defaults::sumeragi::KEY_OVERLAP_GRACE_BLOCKS,
        key_expiry_grace_blocks:
            iroha_config::parameters::defaults::sumeragi::KEY_EXPIRY_GRACE_BLOCKS,
        key_allowed_algorithms: algorithms.iter().copied().collect(),
        key_allowed_hsm_providers: providers
            .iter()
            .map(|provider| (*provider).to_owned())
            .collect(),
    }
}

fn assert_consensus_registration_case(case: ConsensusRegistrationCase) {
    let (label, require_hsm, algorithms, providers, algorithm, hsm_provider, outcome) = case;
    let mut state = state_with_default_runtime(World::default());
    state.set_sumeragi_parameters(sumeragi_key_policy(require_hsm, algorithms, providers));
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let params = consensus_parameters_for_test(&mut state_block, false);
    let mut stx = state_block.transaction();
    let keypair = checked_keypair_with_algorithm(algorithm);
    let (id, record) = pending_validator_key_record(
        label,
        &keypair,
        stx.block_height()
            .saturating_add(params.key_activation_lead_blocks),
        hsm_provider.map(|provider| test_hsm_binding(provider, label, None)),
        None,
    );
    let result = execute_register_consensus_key(&mut stx, id.clone(), record);
    match outcome {
        ConsensusRegistrationOutcome::Success => {
            result.unwrap();
            assert!(
                stx.world.consensus_keys.view().get(&id).is_some(),
                "{case:?}"
            );
        }
        ConsensusRegistrationOutcome::Contains(expected) => {
            assert_validation_contains(result.unwrap_err(), expected)
        }
        ConsensusRegistrationOutcome::Exact(expected) => {
            assert_eq!(
                smart_contract_error_message(result.unwrap_err()),
                expected,
                "{case:?}"
            )
        }
    }
}

#[test]
fn register_consensus_key_policy_matrix() {
    use Algorithm::{BlsNormal as Bls, Ed25519 as Ed};
    use ConsensusRegistrationOutcome::{Contains, Exact, Success};

    const BLS: &[Algorithm] = &[Algorithm::BlsNormal];
    const ED25519: &[Algorithm] = &[Algorithm::Ed25519];
    const PKCS11: &[&str] = &["pkcs11"];
    const SOFTKEY: &[&str] = &["softkey"];
    const NO_ALGORITHMS: &[Algorithm] = &[];
    const NO_PROVIDERS: &[&str] = &[];
    const HSM_REQUIRED: &str = "HSM binding required";
    const ED_NOT_BLS: &str =
        "consensus key algorithm ed25519 is not allowed; allowed: [bls_normal]";
    const PKCS11_NOT_SOFTKEY: &str =
        "HSM provider pkcs11 is not allowed; allowed providers: [softkey]";
    const BLS_NOT_EMPTY: &str = "consensus key algorithm bls_normal is not allowed; allowed: []";
    const SOFTKEY_NOT_EMPTY: &str = "HSM provider softkey is not allowed; allowed providers: []";
    for case in [
        (
            "validator-hsm",
            true,
            BLS,
            PKCS11,
            Bls,
            None,
            Contains(HSM_REQUIRED),
        ),
        (
            "validator-ed25519",
            false,
            BLS,
            PKCS11,
            Ed,
            Some("pkcs11"),
            Exact(ED_NOT_BLS),
        ),
        ("validator-bls-ok", false, BLS, SOFTKEY, Bls, None, Success),
        (
            "validator-ed25519-reject",
            false,
            BLS,
            SOFTKEY,
            Ed,
            Some("softkey"),
            Exact(ED_NOT_BLS),
        ),
        (
            "validator-provider-reject",
            false,
            BLS,
            SOFTKEY,
            Bls,
            Some("pkcs11"),
            Exact(PKCS11_NOT_SOFTKEY),
        ),
        (
            "validator-empty-algos",
            true,
            NO_ALGORITHMS,
            NO_PROVIDERS,
            Bls,
            Some("softkey"),
            Exact(BLS_NOT_EMPTY),
        ),
        (
            "validator-empty-hsm",
            true,
            ED25519,
            NO_PROVIDERS,
            Ed,
            Some("softkey"),
            Exact(SOFTKEY_NOT_EMPTY),
        ),
        (
            "validator-optional-hsm",
            false,
            ED25519,
            NO_PROVIDERS,
            Ed,
            Some("softkey"),
            Exact(SOFTKEY_NOT_EMPTY),
        ),
    ] {
        assert_consensus_registration_case(case);
    }
}

#[test]
fn register_consensus_key_records_lifecycle_history() {
    let state = state_with_default_runtime(World::default());

    sumeragi_status::reset_consensus_keys_for_tests();
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let params = consensus_parameters_for_test(&mut state_block, false);

    let mut stx = state_block.transaction();
    let id = register_pending_validator_key_for_test(
        "validator-history",
        stx.block_height()
            .saturating_add(params.key_activation_lead_blocks),
        Some(test_hsm_binding("pkcs11", "validator/history", None)),
        &mut stx,
    );
    let history = sumeragi_status::consensus_key_history();
    assert!(
        history.iter().any(|rec| rec.id == id),
        "expected lifecycle history to include registered key"
    );
}

#[test]
fn rotate_consensus_key_requires_hsm_when_configured() {
    let state = state_with_default_runtime(World::default());

    sumeragi_status::reset_consensus_keys_for_tests();
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let params = consensus_parameters_for_test(&mut state_block, true);

    let mut stx = state_block.transaction();
    let id_a = register_pending_validator_key_for_test(
        "validator-hsm-required",
        stx.block_height()
            .saturating_add(params.key_activation_lead_blocks),
        Some(test_hsm_binding("pkcs11", "validator/a", Some(0))),
        &mut stx,
    );
    stx.apply();

    let mut stx = state_block.transaction();
    let kp_b = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (id_b, record_b) = pending_validator_key_record(
        "validator-hsm-missing-rotation",
        &kp_b,
        stx.block_height()
            .saturating_add(params.key_activation_lead_blocks + 1),
        None,
        Some(id_a.clone()),
    );
    let err = execute_rotate_consensus_key(&mut stx, id_b, record_b).unwrap_err();
    assert_validation_contains(err, "HSM binding required");
}

#[test]
#[allow(clippy::too_many_lines)]
fn rotate_consensus_key_allows_missing_hsm_when_optional() {
    let mut state = state_with_default_runtime(World::default());

    let sumeragi_cfg = sumeragi_key_policy(false, &[Algorithm::BlsNormal], &["pkcs11"]);
    state.set_sumeragi_parameters(sumeragi_cfg.clone());

    sumeragi_status::reset_consensus_keys_for_tests();
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let params = consensus_parameters_for_test(&mut state_block, false);

    let mut stx = state_block.transaction();
    let id_a = register_pending_validator_key_for_test(
        "validator-hsm-optional-a",
        stx.block_height()
            .saturating_add(params.key_activation_lead_blocks),
        None,
        &mut stx,
    );
    stx.apply();

    let mut stx = state_block.transaction();
    let kp_b = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (id_b, record_b) = pending_validator_key_record(
        "validator-hsm-optional-b",
        &kp_b,
        stx.block_height()
            .saturating_add(params.key_activation_lead_blocks + 2),
        None,
        Some(id_a.clone()),
    );
    execute_rotate_consensus_key(&mut stx, id_b.clone(), record_b.clone()).unwrap();

    let prev = stx.world.consensus_keys.get(&id_a).unwrap();
    let next = stx.world.consensus_keys.get(&id_b).unwrap();
    assert_eq!(prev.status, ConsensusKeyStatus::Retiring);
    assert_eq!(next.status, ConsensusKeyStatus::Pending);
    assert!(
        sumeragi_status::consensus_key_history()
            .iter()
            .any(|entry| entry.id == id_b && entry.hsm.is_none()),
        "lifecycle history should record rotation without HSM when optional"
    );
}

#[test]
fn rotate_consensus_key_marks_previous_retiring() {
    let state = state_with_default_runtime(World::default());

    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let params = consensus_parameters_for_test(&mut state_block, false);

    let mut stx = state_block.transaction();
    let id_a = register_pending_validator_key_for_test(
        "validator-primary",
        stx.block_height()
            .saturating_add(params.key_activation_lead_blocks),
        Some(test_hsm_binding("pkcs11", "validator/0", None)),
        &mut stx,
    );
    stx.apply();

    let mut stx = state_block.transaction();
    let kp_b = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (id_b, record_b) = pending_validator_key_record(
        "validator-next",
        &kp_b,
        stx.block_height()
            .saturating_add(params.key_activation_lead_blocks + 1),
        Some(test_hsm_binding("pkcs11", "validator/1", Some(2))),
        Some(id_a.clone()),
    );
    execute_rotate_consensus_key(&mut stx, id_b.clone(), record_b.clone()).unwrap();

    let prev = stx.world.consensus_keys.get(&id_a).unwrap();
    let next = stx.world.consensus_keys.get(&id_b).unwrap();
    assert_eq!(prev.status, ConsensusKeyStatus::Retiring);
    assert_eq!(next.public_key, record_b.public_key);
}

#[test]
fn set_parameter_updates_mutable_max_clock_drift() {
    default_runtime_transaction!(state, block, state_block, stx);

    SetParameter(Parameter::Sumeragi(SumeragiParameter::MaxClockDriftMs(333)))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let params = stx.world.parameters.get().sumeragi().clone();
    assert_eq!(params.max_clock_drift_ms(), 333);
}

#[test]
fn set_parameter_rejects_heap_limits_outside_the_abi_window() {
    assert_eq!(
        dm_parameter::system::IVM_HEAP_MAX_BYTES,
        ivm::Memory::HEAP_MAX_SIZE
    );
    default_runtime_transaction!(state, block, state_block, stx);

    for parameter in [
        Parameter::SmartContract(SmartContractParameter::Memory(NonZeroU64::MAX)),
        Parameter::Executor(SmartContractParameter::Memory(NonZeroU64::MAX)),
    ] {
        let error = SetParameter::new(parameter)
            .execute(&ALICE_ID, &mut stx)
            .unwrap_err();
        assert_isi_error_contains(error, "exceeds the ABI V1 heap window");
    }

    let maximum = NonZeroU64::new(ivm::Memory::HEAP_MAX_SIZE).unwrap();
    SetParameter::new(Parameter::SmartContract(SmartContractParameter::Memory(
        maximum,
    )))
    .execute(&ALICE_ID, &mut stx)
    .unwrap();
    SetParameter::new(Parameter::Executor(SmartContractParameter::Memory(maximum)))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    assert_eq!(
        stx.world.parameters.get().smart_contract().memory().get(),
        ivm::Memory::HEAP_MAX_SIZE
    );
    assert_eq!(
        stx.world.parameters.get().executor().memory().get(),
        ivm::Memory::HEAP_MAX_SIZE
    );
}

#[test]
fn set_parameter_updates_host_output_limits() {
    default_runtime_transaction!(state, block, state_block, stx);
    let max_items = NonZeroU64::new(19).unwrap();
    let max_bytes = NonZeroU64::new(65_536).unwrap();

    for parameter in [
        Parameter::SmartContract(SmartContractParameter::MaxOutputItems(max_items)),
        Parameter::SmartContract(SmartContractParameter::MaxOutputBytes(max_bytes)),
        Parameter::Executor(SmartContractParameter::MaxOutputItems(max_items)),
        Parameter::Executor(SmartContractParameter::MaxOutputBytes(max_bytes)),
    ] {
        SetParameter::new(parameter)
            .execute(&ALICE_ID, &mut stx)
            .unwrap();
    }

    assert_eq!(
        stx.world
            .parameters
            .get()
            .smart_contract()
            .max_output_items(),
        max_items
    );
    assert_eq!(
        stx.world
            .parameters
            .get()
            .smart_contract()
            .max_output_bytes(),
        max_bytes
    );
    assert_eq!(
        stx.world.parameters.get().executor().max_output_items(),
        max_items
    );
    assert_eq!(
        stx.world.parameters.get().executor().max_output_bytes(),
        max_bytes
    );
}

#[test]
fn set_parameter_retention_request_requires_exact_ancestor_and_lineage() {
    use dm_sorafs::reputation::{
        ReputationFinalizedArchiveRetentionRequestV1, ReputationFinalizedArchiveRetentionTargetV1,
    };

    let chain_id = iroha_data_model::ChainId::from("retention-request-execution");
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state =
        State::new_with_chain_for_testing(World::default(), kura, query_handle, chain_id.clone());
    let committed_hash_bytes = |byte| *Hash::prehashed([byte; Hash::LENGTH]).as_ref();
    {
        let mut block_hashes = state.block_hashes.block();
        for byte in [0x51, 0x52] {
            block_hashes.push_for_tests(
                iroha_crypto::HashOf::<dm_block::BlockHeader>::from_untyped_unchecked(
                    Hash::prehashed([byte; Hash::LENGTH]),
                ),
            );
        }
        block_hashes.commit_for_tests();
    }
    let header = test_block_header(3);
    let mut state_block = state.block(header);
    let mut stx = state_block.transaction();
    let request = |sequence, predecessor, height, hash| {
        ReputationFinalizedArchiveRetentionRequestV1::try_new(
            chain_id.clone(),
            sequence,
            predecessor,
            ReputationFinalizedArchiveRetentionTargetV1::try_new(height, hash).unwrap(),
        )
        .unwrap()
    };

    let first = request(1, None, 1, committed_hash_bytes(0x51));
    SetParameter::new(Parameter::Custom(first.clone().into_custom_parameter()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    SetParameter::new(Parameter::Custom(first.clone().into_custom_parameter()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let wrong_hash = request(2, Some(first.request_digest), 2, [0x53; 32]);
    let error = SetParameter::new(Parameter::Custom(wrong_hash.into_custom_parameter()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert_isi_error_contains(error, "target hash is not the committed ancestor");

    let skipped = request(3, Some(first.request_digest), 2, committed_hash_bytes(0x52));
    let error = SetParameter::new(Parameter::Custom(skipped.into_custom_parameter()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert_isi_error_contains(error, "sequence is not contiguous");

    let successor = request(2, Some(first.request_digest), 2, committed_hash_bytes(0x52));
    SetParameter::new(Parameter::Custom(successor.clone().into_custom_parameter()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let rollback = request(
        3,
        Some(successor.request_digest),
        1,
        committed_hash_bytes(0x51),
    );
    let error = SetParameter::new(Parameter::Custom(rollback.into_custom_parameter()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert_isi_error_contains(error, "target did not advance");
}

#[test]
fn set_parameter_rejects_zero_npos_reconfig_fields() {
    let state = state_with_default_runtime(World::default());
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    for (params, expected) in [
        (
            SumeragiNposParameters {
                evidence_horizon_blocks: 0,
                ..Default::default()
            },
            "sumeragi.npos.reconfig.evidence_horizon_blocks must be greater than zero",
        ),
        (
            SumeragiNposParameters {
                activation_lag_blocks: 0,
                ..Default::default()
            },
            "sumeragi.npos.reconfig.activation_lag_blocks must be greater than zero",
        ),
        (
            SumeragiNposParameters {
                slashing_delay_blocks: 0,
                ..Default::default()
            },
            "sumeragi.npos.reconfig.slashing_delay_blocks must be greater than zero",
        ),
    ] {
        let mut stx = state_block.transaction();
        let error = SetParameter(Parameter::Custom(params.into_custom_parameter()))
            .execute(&ALICE_ID, &mut stx)
            .unwrap_err();
        match error {
            Error::InvalidParameter(InvalidParameterError::SmartContract(message)) => {
                assert_eq!(message, expected)
            }
            other => panic!("unexpected error type: {other:?}"),
        }
    }
}

#[test]
fn malformed_manage_verifying_keys_payload_does_not_authorize_registration() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap);
    let malformed = Permission::new(
        "CanManageVerifyingKeys".parse().unwrap(),
        iroha_primitives::json::Json::from("circuit_identity_v1"),
    );
    Grant::account_permission(malformed, ALICE_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    stx.apply();

    let id = VerifyingKeyId::new("halo2/ipa", "vk_payload_confusion");
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![1, 2, 3]);
    let record = active_halo2_vk_record(1, TEST_HALO2_CIRCUIT_ID, [0x50; 32], vk_box);

    let mut stx = state_block.transaction();
    let err = execute_register_vk(&mut stx, id, record).unwrap_err();
    assert_validation_contains(err, "not permitted: CanManageVerifyingKeys");
}

#[test]
fn update_vk_rejects_circuit_identity_change_without_rewriting_index() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let id = VerifyingKeyId::new("halo2/ipa", "vk_identity");
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![4, 5, 6]);
    let current = active_halo2_vk_record(1, TEST_HALO2_CIRCUIT_ID, [0x51; 32], vk_box);

    let mut stx = state_block.transaction();
    execute_register_vk(&mut stx, id.clone(), current.clone()).unwrap();
    stx.apply();

    let mut replacement = current.clone();
    replacement.version = 2;
    replacement.circuit_id = TEST_OTHER_HALO2_CIRCUIT_ID.to_owned();
    let mut stx = state_block.transaction();
    let err = execute_update_vk(&mut stx, id.clone(), replacement).unwrap_err();
    assert_validation_contains(err, "circuit_id cannot change");

    let old_index = (TEST_HALO2_CIRCUIT_ID.to_owned(), 1);
    let forged_index = (TEST_OTHER_HALO2_CIRCUIT_ID.to_owned(), 2);
    assert_eq!(stx.world.verifying_keys.get(&id), Some(&current));
    assert_eq!(
        stx.world.verifying_keys_by_circuit.get(&old_index),
        Some(&id)
    );
    assert!(
        stx.world
            .verifying_keys_by_circuit
            .get(&forged_index)
            .is_none()
    );
}

#[test]
fn update_vk_rejects_non_ipa_backend() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    // Seed registry with a valid record
    let stx = state_block.transaction();
    let id = VerifyingKeyId::new("halo2/ipa", "vk_update");
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![1, 2, 3]);
    let rec = active_halo2_vk_record(1, TEST_HALO2_CIRCUIT_ID, [0x51; 32], vk_box.clone());
    register_verifying_key_for_test(stx, id.clone(), rec);

    // Attempt to update with a different supported engine tag.
    let mut stx = state_block.transaction();
    let mut new_rec = active_halo2_vk_record(2, TEST_HALO2_CIRCUIT_ID, [0x52; 32], vk_box);
    new_rec.backend = BackendTag::Stark;
    new_rec.curve = "goldilocks".to_owned();
    new_rec.key = Some(VerifyingKeyBox::new("stark/fri".into(), vec![4, 5, 6]));
    new_rec.gas_schedule_id = Some("stark_default".into());
    let err = execute_update_vk(&mut stx, id.clone(), new_rec).unwrap_err();
    assert_validation_contains(err, "backend cannot change");
}

#[test]
fn update_vk_rejects_non_production_existing_backend_labels() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    const UNSUPPORTED: &str = "unsupported verifying key backends";
    const DEVELOPER: &str = "developer-only verifying key backends";
    const PRODUCTION: &str = "production-claim verifying key backends";
    const TRUSTED: &str = "trusted-setup verifying key backends";
    for (idx, (backend, expected_msg)) in [
        ("halo2/ipa/orchard", UNSUPPORTED),
        ("stark/fri/miden", UNSUPPORTED),
        ("anonymous-pgc", UNSUPPORTED),
        ("halo2/mock", DEVELOPER),
        ("stark/fri/mock", DEVELOPER),
        ("stark/fri/debug", DEVELOPER),
        ("halo2/ipa:production-ready", PRODUCTION),
        ("stark/fri/security-review-passed", PRODUCTION),
        ("halo2/kzg", TRUSTED),
        ("stark/fri/kzg", TRUSTED),
        ("halo2/unknown-native-v1", UNSUPPORTED),
        ("stark/unknown-native-v1", UNSUPPORTED),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("vk_update_non_production_{idx}");
        let id = VerifyingKeyId::new(backend, name.clone());
        let circuit_id = format!("{backend}:old-circuit");
        let old_rec = generic_vk_record_without_key(backend, &circuit_id, 1, 0x75, 0x76);

        let mut stx = state_block.transaction();
        stx.world.verifying_keys.insert(id.clone(), old_rec.clone());
        stx.world
            .verifying_keys_by_circuit
            .insert((old_rec.circuit_id.clone(), old_rec.version), id.clone());
        stx.apply();

        let new_rec = generic_vk_record_without_key(backend, &circuit_id, 2, 0x75, 0x77);
        let mut stx = state_block.transaction();
        let err = execute_update_vk(&mut stx, id, new_rec).unwrap_err();
        assert_validation_contains(err, expected_msg);
    }
}

#[test]
fn update_vk_rejects_inline_key_length_mismatch() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let stx = state_block.transaction();
    let id = VerifyingKeyId::new("halo2/ipa", "vk_update_bad_len");
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![1, 2, 3]);
    let rec = active_halo2_vk_record(1, TEST_HALO2_CIRCUIT_ID, [0x53; 32], vk_box.clone());
    register_verifying_key_for_test(stx, id.clone(), rec);

    let mut stx = state_block.transaction();
    let mut new_rec = active_halo2_vk_record(2, TEST_HALO2_CIRCUIT_ID, [0x54; 32], vk_box);
    new_rec.vk_len = 4;
    let err = execute_update_vk(&mut stx, id, new_rec).unwrap_err();
    let msg = smart_contract_error_message(err);
    assert!(msg.contains("vk_len"), "unexpected msg: {msg}");
}

#[cfg(feature = "zk-stark")]
#[test]
fn update_vk_rejects_mixed_case_stark_curve() {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let stx = state_block.transaction();
    let backend = "stark/fri/sha256-goldilocks";
    let id = VerifyingKeyId::new(backend, "vk_stark_update_curve");
    let circuit_id = "stark/fri/sha256-goldilocks:update-curve";
    let vk_payload = crate::zk_stark::StarkFriVerifyingKeyV1 {
        version: 1,
        circuit_id: circuit_id.into(),
        n_log2: 4,
        blowup_log2: 2,
        fold_arity: 2,
        queries: 2,
        merkle_arity: 2,
        hash_fn: crate::zk_stark::STARK_HASH_SHA256_V1,
    };
    let vk_box = VerifyingKeyBox::new(backend.into(), norito::to_bytes(&vk_payload).unwrap());
    let rec = active_stark_vk_record(1, circuit_id, "goldilocks", [0x51; 32], vk_box.clone());
    register_verifying_key_for_test(stx, id.clone(), rec);

    let mut stx = state_block.transaction();
    let new_rec = active_stark_vk_record(2, circuit_id, "GoLdIlOcKs", [0x52; 32], vk_box);
    let err = execute_update_vk(&mut stx, id, new_rec).unwrap_err();
    assert_validation_contains(err, "verifying key curve must be \"goldilocks\"");
}

#[derive(Clone, Copy)]
enum RegisteredProofRejection {
    MissingCircuitIndex,
    RegistryMissingCircuitIndex,
    CrossEngineRecord,
    MissingKeyBytes,
    WrongEnvelopeTag,
    StoredKeyBackend,
    MissingGasSchedule,
}

fn assert_registered_proof_rejected(case: RegisteredProofRejection) {
    let state = state_with_default_runtime(World::default());
    let mut block = state.block(test_block_header(1));
    let (name, key_bytes, public_inputs, proof_bytes, schema, expected) = match case {
        RegisteredProofRejection::MissingCircuitIndex => (
            "vk_live",
            vec![7, 7, 7],
            vec![1, 2, 3],
            vec![4, 5, 6],
            [0x62; 32],
            "circuit/version",
        ),
        RegisteredProofRejection::RegistryMissingCircuitIndex => {
            let inputs = vec![1, 2, 3];
            let schema = CryptoHash::new(&inputs).into();
            (
                "vk_registry_invariant_missing_circuit_index",
                vec![3, 5, 7],
                inputs,
                vec![9, 8, 7],
                schema,
                "verifying key circuit/version not active",
            )
        }
        RegisteredProofRejection::CrossEngineRecord => {
            let inputs = vec![1, 2, 3, 0];
            let schema = CryptoHash::new(&inputs).into();
            (
                "vk_bad_record_tag_0",
                vec![0, 2, 3],
                inputs,
                vec![4, 5, 6, 0],
                schema,
                "verifying key backend mismatch",
            )
        }
        RegisteredProofRejection::MissingKeyBytes => {
            let inputs = vec![1, 2, 3];
            let schema = CryptoHash::new(&inputs).into();
            (
                "vk_missing_bytes",
                vec![6, 6, 6],
                inputs,
                vec![4, 5, 6],
                schema,
                "verifying key bytes missing",
            )
        }
        RegisteredProofRejection::WrongEnvelopeTag => {
            let inputs = vec![1, 2, 3, 4];
            let schema = CryptoHash::new(&inputs).into();
            (
                "vk_wrong_envelope_tag",
                vec![7, 7, 1],
                inputs,
                vec![4, 5, 6],
                schema,
                "OpenVerifyEnvelope backend tag mismatch",
            )
        }
        RegisteredProofRejection::StoredKeyBackend => {
            let inputs = vec![1, 2, 3];
            let schema = CryptoHash::new(&inputs).into();
            (
                "vk_registry_invariant_stored_key_backend",
                vec![3, 5, 7],
                inputs,
                vec![9, 8, 7],
                schema,
                "verifying key backend mismatch",
            )
        }
        RegisteredProofRejection::MissingGasSchedule => (
            "vk_gas",
            vec![8, 8, 8],
            vec![1, 2, 3],
            vec![4, 5, 6],
            [0x64; 32],
            "gas_schedule_id",
        ),
    };
    let key_backend = if matches!(case, RegisteredProofRejection::StoredKeyBackend) {
        "stark/fri"
    } else {
        "halo2/ipa"
    };
    let vk_id = VerifyingKeyId::new("halo2/ipa", name);
    let key = VerifyingKeyBox::new(key_backend.into(), key_bytes);
    let commitment = hash_vk(&key);
    let mut record = active_halo2_vk_record(1, TEST_HALO2_CIRCUIT_ID, schema, key);
    if matches!(case, RegisteredProofRejection::CrossEngineRecord) {
        record.backend = BackendTag::Stark;
        record.curve = "goldilocks".to_owned();
    }
    let register_normally = !matches!(
        case,
        RegisteredProofRejection::RegistryMissingCircuitIndex
            | RegisteredProofRejection::CrossEngineRecord
            | RegisteredProofRejection::StoredKeyBackend
    );
    let mut setup = block.transaction();
    bootstrap_alice_account(&mut setup);
    if register_normally {
        grant_manage_verifying_keys(&mut setup);
        setup.apply();
        register_verifying_key_for_test(block.transaction(), vk_id.clone(), record);
    } else {
        setup
            .world
            .verifying_keys
            .insert(vk_id.clone(), record.clone());
        if !matches!(case, RegisteredProofRejection::RegistryMissingCircuitIndex) {
            setup
                .world
                .verifying_keys_by_circuit
                .insert((record.circuit_id.clone(), record.version), vk_id.clone());
        }
        setup.apply();
    }
    if matches!(
        case,
        RegisteredProofRejection::MissingCircuitIndex
            | RegisteredProofRejection::MissingKeyBytes
            | RegisteredProofRejection::MissingGasSchedule
    ) {
        let mut corrupt = block.transaction();
        match case {
            RegisteredProofRejection::MissingCircuitIndex => {
                corrupt
                    .world
                    .verifying_keys_by_circuit
                    .remove((TEST_HALO2_CIRCUIT_ID.to_owned(), 1));
            }
            RegisteredProofRejection::MissingKeyBytes => {
                corrupt.world.verifying_keys.get_mut(&vk_id).unwrap().key = None;
            }
            RegisteredProofRejection::MissingGasSchedule => {
                corrupt
                    .world
                    .verifying_keys
                    .get_mut(&vk_id)
                    .unwrap()
                    .gas_schedule_id = None;
            }
            _ => unreachable!(),
        }
        corrupt.apply();
    }
    let envelope_tag = if matches!(case, RegisteredProofRejection::WrongEnvelopeTag) {
        BackendTag::Stark
    } else {
        BackendTag::Halo2IpaPasta
    };
    let attachment = open_verify_attachment(
        vk_id,
        envelope_tag,
        TEST_HALO2_CIRCUIT_ID,
        commitment,
        public_inputs,
        proof_bytes,
        Vec::new(),
    );
    let error = execute_verify_proof_for_test(&mut block.transaction(), attachment).unwrap_err();
    if matches!(
        case,
        RegisteredProofRejection::MissingCircuitIndex
            | RegisteredProofRejection::RegistryMissingCircuitIndex
            | RegisteredProofRejection::MissingGasSchedule
    ) {
        assert!(matches!(
            error,
            ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(msg))
                if msg.contains(expected)
        ));
    } else {
        assert_validation_contains(error, expected);
    }
}

#[test]
fn verify_proof_requires_open_verify_envelope() {
    active_halo2_verification_fixture!(
        state, block, exec, vk_id, _vk;
        name: "vk_env", key: vec![5, 4, 3], circuit: TEST_HALO2_CIRCUIT_ID,
        schema: [0x63; 32]
    );

    let proof_box = ProofBox::new("halo2/ipa".into(), vec![0xAA]);
    let attachment = ProofAttachment::new_ref("halo2/ipa".into(), proof_box.clone(), vk_id);
    let mut stx_verify = block.transaction();
    let err = execute_verify_proof_for_test(&mut stx_verify, attachment).unwrap_err();
    let msg = smart_contract_error_message(err);
    assert!(msg.contains("OpenVerifyEnvelope"), "unexpected msg: {msg}");
}

#[test]
fn verify_proof_rejects_non_backend_labels_before_registry_lookup() {
    assert_proof_backend_labels_rejected(
        UNSUPPORTED_PROTOCOL_BACKEND_LABELS,
        "vk_pending_proof_label",
        "protocol name must reject before registry lookup",
        "unsupported proof backends",
    );
    assert_proof_backend_labels_rejected(
        PRODUCTION_CLAIM_VERIFIER_LABELS,
        "vk_production_claim_proof",
        "production-claim proof backend must reject before registry lookup",
        "production-claim proof backends",
    );
}

#[test]
fn verify_proof_rejects_inline_verifying_key() {
    default_runtime_transaction!(state, dummy_block, block, stx);
    bootstrap_alice_account(&mut stx);
    stx.apply();

    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![5, 4, 3]);
    let attachment = open_verify_attachment(
        VerifyingKeyId::new("halo2/ipa", "missing"),
        BackendTag::Halo2IpaPasta,
        TEST_HALO2_CIRCUIT_ID,
        hash_vk(&vk_box),
        Vec::new(),
        vec![1, 2, 3],
        Vec::new(),
    );

    let mut stx_verify = block.transaction();
    let err = execute_verify_proof_for_test(&mut stx_verify, attachment).unwrap_err();
    assert_validation_contains(err, "registered verifying key reference");
}

#[test]
fn verify_proof_records_invalid_cryptographic_proof_as_rejected() {
    let public_inputs = vec![1, 2, 3];
    let public_inputs_schema_hash: [u8; 32] = CryptoHash::new(&public_inputs).into();
    active_halo2_verification_fixture!(
        state, block, exec, vk_id, vk_box;
        name: "vk_invalid_proof", key: vec![9, 9, 9], circuit: TEST_HALO2_CIRCUIT_ID,
        schema: public_inputs_schema_hash
    );
    let attachment = open_verify_attachment(
        vk_id,
        BackendTag::Halo2IpaPasta,
        TEST_HALO2_CIRCUIT_ID,
        hash_vk(&vk_box),
        public_inputs,
        vec![4, 5, 6],
        Vec::new(),
    );
    let pid = ProofId {
        backend: attachment.backend.clone(),
        proof_hash: crate::zk::hash_proof(&attachment.proof),
    };
    let mut stx_verify = block.transaction();
    execute_verify_proof_for_test(&mut stx_verify, attachment).unwrap();
    let record = stx_verify.world.proofs.get(&pid).unwrap();
    assert_eq!(
        record.status,
        ProofStatus::Rejected,
        "invalid proof bytes must not produce a verified proof record"
    );
}

#[test]
fn verify_proof_rejects_envelope_metadata_mismatches() {
    #[derive(Clone, Copy)]
    enum Tamper {
        AuxiliaryBytes,
        PublicInputs,
        ZeroVerifyingKeyHash,
        VerifyingKeyHash,
        InactiveKey,
    }

    use Tamper as T;
    for (suffix, tamper, expected_msg) in [
        ("auxiliary", T::AuxiliaryBytes, BAD_AUX),
        ("schema", T::PublicInputs, BAD_SCHEMA_HASH),
        ("zero_vk_hash", T::ZeroVerifyingKeyHash, BAD_ZERO_HASH),
        ("vk_hash", T::VerifyingKeyHash, BAD_HASH),
        ("inactive", T::InactiveKey, INACTIVE_KEY),
    ] {
        let state = state_with_default_runtime(World::default());

        let header = test_block_header(1);
        let mut block = state.block(header);
        let mut stx = block.transaction();
        bootstrap_alice_account(&mut stx);
        grant_manage_verifying_keys(&mut stx);
        stx.apply();

        let stx = block.transaction();
        let circuit_id = TEST_HALO2_CIRCUIT_ID.to_owned();
        let vk_id = VerifyingKeyId::new(
            "halo2/ipa",
            format!("vk_invalid_metadata_{suffix}").as_str(),
        );
        let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![3, 1, 4]);
        let vk_commitment = hash_vk(&vk_box);
        let expected_public_inputs = vec![1, 2, 3];
        let public_inputs_schema_hash: [u8; 32] = CryptoHash::new(&expected_public_inputs).into();
        let mut rec = active_halo2_vk_record(1, &circuit_id, public_inputs_schema_hash, vk_box);
        rec.status = if matches!(tamper, Tamper::InactiveKey) {
            ConfidentialStatus::Proposed
        } else {
            ConfidentialStatus::Active
        };
        register_verifying_key_for_test(stx, vk_id.clone(), rec);

        let mut envelope_public_inputs = expected_public_inputs;
        let mut envelope_vk_hash = vk_commitment;
        let mut envelope_aux = Vec::new();
        match tamper {
            Tamper::AuxiliaryBytes => envelope_aux = b"ignored-hint".to_vec(),
            Tamper::PublicInputs => envelope_public_inputs = vec![9, 9, 9],
            Tamper::ZeroVerifyingKeyHash => envelope_vk_hash = [0u8; 32],
            Tamper::VerifyingKeyHash => envelope_vk_hash[0] ^= 0x80,
            Tamper::InactiveKey => {}
        }
        let attachment = open_verify_attachment(
            vk_id.clone(),
            BackendTag::Halo2IpaPasta,
            &circuit_id,
            envelope_vk_hash,
            envelope_public_inputs,
            vec![4, 5, 6],
            envelope_aux,
        );
        let mut stx_verify = block.transaction();
        let err = execute_verify_proof_for_test(&mut stx_verify, attachment).unwrap_err();
        assert_validation_contains(err, expected_msg);
    }
}

#[test]
fn verify_proof_rejects_existing_proof_record() {
    let state = state_with_default_runtime(World::default());

    let header = test_block_header(1);
    let mut block = state.block(header);

    let vk_id = VerifyingKeyId::new("halo2/ipa", "vk_replay_existing");
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![2, 4, 6, 8]);
    let vk_commitment = hash_vk(&vk_box);
    let public_inputs = vec![1, 2, 3];
    let public_inputs_schema_hash: [u8; 32] = CryptoHash::new(&public_inputs).into();
    let rec = active_halo2_vk_record(1, TEST_HALO2_CIRCUIT_ID, public_inputs_schema_hash, vk_box);

    let attachment = open_verify_attachment(
        vk_id.clone(),
        BackendTag::Halo2IpaPasta,
        TEST_HALO2_CIRCUIT_ID,
        vk_commitment,
        public_inputs,
        vec![9, 8, 7],
        Vec::new(),
    );
    let pid = ProofId {
        backend: attachment.backend.clone(),
        proof_hash: crate::zk::hash_proof(&attachment.proof),
    };

    let mut stx = block.transaction();
    bootstrap_alice_account(&mut stx);
    stx.world.verifying_keys.insert(vk_id.clone(), rec.clone());
    stx.world
        .verifying_keys_by_circuit
        .insert((rec.circuit_id.clone(), rec.version), vk_id.clone());
    stx.world.proofs.insert(
        pid.clone(),
        ProofRecord {
            id: pid,
            vk_ref: Some(vk_id),
            vk_commitment: Some(vk_commitment),
            status: ProofStatus::Rejected,
            verified_at_height: Some(1),
            bridge: None,
        },
    );
    stx.apply();

    let mut stx_verify = block.transaction();
    let err = execute_verify_proof_for_test(&mut stx_verify, attachment).unwrap_err();
    assert!(
        matches!(
            err,
            ValidationFail::InstructionFailed(InstructionExecutionError::Repetition(_))
        ),
        "expected duplicate proof repetition, got {err:?}"
    );
}

#[test]
fn verify_proof_rejects_registry_invariants() {
    for case in [
        RegisteredProofRejection::MissingCircuitIndex,
        RegisteredProofRejection::CrossEngineRecord,
        RegisteredProofRejection::MissingKeyBytes,
        RegisteredProofRejection::WrongEnvelopeTag,
        RegisteredProofRejection::RegistryMissingCircuitIndex,
        RegisteredProofRejection::StoredKeyBackend,
        RegisteredProofRejection::MissingGasSchedule,
    ] {
        assert_registered_proof_rejected(case);
    }
}

fn install_endorsement_keys(stx: &mut StateTransaction<'_, '_>, keys: &[KeyPair]) {
    for (idx, kp) in keys.iter().enumerate() {
        let id = ConsensusKeyId::new(
            ConsensusKeyRole::Endorsement,
            Ident::from_str(&format!("endorser-{idx}")).unwrap(),
        );
        let rec = ConsensusKeyRecord {
            id: id.clone(),
            public_key: kp.public_key().clone(),
            pop: None,
            activation_height: 0,
            expiry_height: None,
            hsm: None,
            replaces: None,
            status: ConsensusKeyStatus::Active,
        };
        stx.world.consensus_keys.insert(id.clone(), rec);
        stx.world
            .consensus_keys_by_pk
            .insert(kp.public_key().to_string(), vec![id]);
    }
}

fn make_endorsement(
    domain_id: &DomainId,
    committee_id: &str,
    issued_at_height: u64,
    expires_at_height: u64,
    scope: DomainEndorsementScope,
    signers: &[KeyPair],
) -> DomainEndorsement {
    let mut endorsement = DomainEndorsement {
        version: dm_nexus::DOMAIN_ENDORSEMENT_VERSION_V1,
        domain_id: domain_id.clone(),
        committee_id: committee_id.to_owned(),
        statement_hash: Hash::new(domain_id.to_string().as_bytes()),
        issued_at_height,
        expires_at_height,
        scope,
        signatures: Vec::new(),
        metadata: Metadata::default(),
    };
    let body_hash = endorsement.body_hash();
    for kp in signers {
        let sig = checked_signature(kp.private_key(), body_hash.as_ref());
        endorsement.signatures.push(DomainEndorsementSignature {
            signer: kp.public_key().clone(),
            signature: sig,
        });
    }
    endorsement
}

fn endorsed_domain(
    domain_id: DomainId,
    issued_at_height: u64,
    expires_at_height: u64,
    signers: &[KeyPair],
) -> (
    DomainId,
    iroha_data_model::domain::NewDomain,
    iroha_crypto::HashOf<DomainEndorsement>,
) {
    let canonical_label = name::canonicalize_domain_label(domain_id.name.as_ref()).unwrap();
    let canonical_id = DomainId::try_new(&canonical_label, domain_id.dataspace().as_ref()).unwrap();
    let endorsement = make_endorsement(
        &canonical_id,
        "default",
        issued_at_height,
        expires_at_height,
        DomainEndorsementScope::default(),
        signers,
    );
    let hash = endorsement.body_hash();
    let mut domain = Domain::new(domain_id);
    domain.metadata.insert(
        Name::from_str("endorsement").unwrap(),
        Json::new(endorsement),
    );
    (canonical_id, domain, hash)
}

#[test]
fn contract_binding_mutations_require_runtime_lifecycle_authority() {
    testing_transaction!(state, header, block, stx);
    Register::account(Account::new(ALICE_ID.clone()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    let attacker = AccountId::new(checked_keypair().public_key().clone());
    Register::account(Account::new(attacker.clone()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    protect_governance_namespace(&mut stx, "dataspace:1");

    let (program, manifest) = minimal_contract_artifact();
    let code_hash = manifest.code_hash.unwrap();
    let register_bytes = scode::RegisterSmartContractBytes {
        code_hash,
        code: program,
    };
    assert_contract_lifecycle_permission_denied(
        register_bytes.clone().execute(&attacker, &mut stx),
    );
    assert!(stx.world.contract_code.get(&code_hash).is_none());

    Grant::account_permission(
        Permission::new(
            "CanRegisterSmartContractCode".to_owned(),
            Json::from(norito::json!({ "scope": "wrong" })),
        ),
        attacker.clone(),
    )
    .execute(&attacker, &mut stx)
    .unwrap();
    assert_contract_lifecycle_permission_denied(
        register_bytes.clone().execute(&attacker, &mut stx),
    );
    assert!(
        stx.world.contract_code.get(&code_hash).is_none(),
        "malformed same-name permission must apply no bytecode mutation"
    );

    let upload_hash = Hash::new(b"unprivileged pending upload");
    let upload = scode::UploadSmartContractCodeChunk {
        code_hash: upload_hash,
        total_size: 3,
        chunk_index: 0,
        chunk_count: 1,
        chunk: vec![1, 2, 3],
    };
    assert_contract_lifecycle_permission_denied(upload.execute(&attacker, &mut stx));
    let attacker_upload_key = SmartContractCodeUploadKey::new(attacker.clone(), upload_hash);
    assert!(
        stx.world
            .contract_code_uploads
            .get(&attacker_upload_key)
            .is_none(),
        "rejected chunk upload must not create a descriptor"
    );
    assert!(
        stx.world
            .contract_code_upload_chunks
            .iter()
            .all(|(key, _)| &key.upload != &attacker_upload_key),
        "rejected chunk upload must not stage bytes"
    );

    assert_contract_lifecycle_permission_denied(
        scode::FinalizeSmartContractCodeUpload {
            code_hash: upload_hash,
            total_size: 3,
            chunk_count: 1,
        }
        .execute(&attacker, &mut stx),
    );
    assert!(
        stx.world
            .contract_code_uploads
            .get(&attacker_upload_key)
            .is_none(),
        "rejected finalization must not create staging"
    );

    stx.world.contract_code_uploads.insert(
        attacker_upload_key.clone(),
        SmartContractCodeUploadDescriptor {
            total_size: 3,
            chunk_count: 1,
        },
    );
    stx.world.contract_code_upload_chunks.insert(
        SmartContractCodeUploadChunkKey::new(attacker_upload_key.clone(), 0),
        vec![1, 2, 3],
    );
    scode::CancelSmartContractCodeUpload {
        code_hash: upload_hash,
    }
    .execute(&attacker, &mut stx)
    .unwrap();
    assert!(
        stx.world
            .contract_code_uploads
            .get(&attacker_upload_key)
            .is_none()
    );
    assert!(
        stx.world
            .contract_code_upload_chunks
            .iter()
            .all(|(key, _)| &key.upload != &attacker_upload_key)
    );

    grant_contract_lifecycle_authority(&mut stx, &ALICE_ID);
    register_bytes.clone().execute(&ALICE_ID, &mut stx).unwrap();

    let remove_bytes = scode::RemoveSmartContractBytes {
        code_hash,
        reason: Some("permission regression fixture".to_owned()),
    };
    assert_contract_lifecycle_permission_denied(remove_bytes.clone().execute(&attacker, &mut stx));
    assert!(stx.world.contract_code.get(&code_hash).is_some());
    remove_bytes.execute(&ALICE_ID, &mut stx).unwrap();
    assert!(stx.world.contract_code.get(&code_hash).is_none());
    register_bytes.execute(&ALICE_ID, &mut stx).unwrap();

    let register_manifest = scode::RegisterSmartContractCode {
        manifest: manifest.signed(&ALICE_KEYPAIR),
    };
    assert_contract_lifecycle_permission_denied(
        register_manifest.clone().execute(&attacker, &mut stx),
    );
    assert!(stx.world.contract_manifests.get(&code_hash).is_none());
    register_manifest.execute(&ALICE_ID, &mut stx).unwrap();

    let contract_address = ContractAddress::derive(
        dm_account::address::chain_discriminant(),
        &ALICE_ID,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap();

    let activate = scode::ActivateContractInstance {
        contract_address: contract_address.clone(),
        code_hash,
    };
    assert_contract_lifecycle_permission_denied(activate.clone().execute(&attacker, &mut stx));
    assert!(
        stx.world
            .contract_instances
            .get(&contract_address)
            .is_none(),
        "rejected first binding must not mutate the instance registry"
    );

    activate.clone().execute(&ALICE_ID, &mut stx).unwrap();

    assert_eq!(
        stx.world.contract_instances.get(&contract_address),
        Some(&code_hash)
    );

    let deactivate = scode::DeactivateContractInstance {
        contract_address: contract_address.clone(),
        reason: Some("adversarial ABA attempt".to_owned()),
    };
    assert_contract_lifecycle_permission_denied(deactivate.clone().execute(&attacker, &mut stx));
    assert_eq!(
        stx.world.contract_instances.get(&contract_address),
        Some(&code_hash),
        "rejected deactivation must preserve the live binding"
    );
    assert_contract_lifecycle_permission_denied(activate.clone().execute(&attacker, &mut stx));

    deactivate.execute(&ALICE_ID, &mut stx).unwrap();
    assert!(
        stx.world
            .contract_instances
            .get(&contract_address)
            .is_none()
    );
    assert_contract_lifecycle_permission_denied(activate.clone().execute(&attacker, &mut stx));
    assert!(
        stx.world
            .contract_instances
            .get(&contract_address)
            .is_none()
    );
    activate.execute(&ALICE_ID, &mut stx).unwrap();
    assert_eq!(
        stx.world.contract_instances.get(&contract_address),
        Some(&code_hash)
    );
}

#[test]
fn native_upload_finalization_enforces_live_cycle_ceiling_and_retains_staging() {
    testing_transaction!(state, header, block, stx);
    Register::account(Account::new(ALICE_ID.clone()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    grant_contract_lifecycle_authority(&mut stx, &ALICE_ID);
    stx.pipeline.ivm_max_cycles_upper_bound = NonZeroU64::new(1).unwrap();

    let (artifact, manifest) = contract_artifact_with_max_cycles(2);
    let code_hash = manifest.code_hash.unwrap();
    let total_size = u64::try_from(artifact.len()).unwrap();
    assert!(artifact.len() <= dm_isi::smart_contract_code::SMART_CONTRACT_CODE_CHUNK_BYTES);
    scode::UploadSmartContractCodeChunk {
        code_hash,
        total_size,
        chunk_index: 0,
        chunk_count: 1,
        chunk: artifact,
    }
    .execute(&ALICE_ID, &mut stx)
    .unwrap();

    let error = scode::FinalizeSmartContractCodeUpload {
        code_hash,
        total_size,
        chunk_count: 1,
    }
    .execute(&ALICE_ID, &mut stx)
    .unwrap_err();
    assert!(
        matches!(
            &error,
            InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(message)
            ) if message.contains("upper bound")
        ),
        "unexpected cycle-ceiling error: {error:?}"
    );
    let upload_key = SmartContractCodeUploadKey::new(ALICE_ID.clone(), code_hash);
    assert!(stx.world.contract_code.get(&code_hash).is_none());
    assert!(stx.world.contract_code_uploads.get(&upload_key).is_some());
    assert!(
        stx.world
            .contract_code_upload_chunks
            .get(&SmartContractCodeUploadChunkKey::new(upload_key.clone(), 0))
            .is_some(),
        "failed cycle-ceiling finalization must retain staged bytes"
    );

    scode::CancelSmartContractCodeUpload { code_hash }
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    assert!(stx.world.contract_code_uploads.get(&upload_key).is_none());
    assert!(
        stx.world
            .contract_code_upload_chunks
            .iter()
            .all(|(key, _)| &key.upload != &upload_key)
    );
}

fn contract_deployment(
    nonce: u64,
    contract_address: ContractAddress,
    code_hash: Hash,
    contract_alias: ContractAlias,
    expected_previous_contract_address: Option<ContractAddress>,
) -> scode::CommitContractDeployment {
    scode::CommitContractDeployment {
        expected_deploy_nonce: nonce,
        contract_address,
        code_hash,
        contract_alias,
        lease_expiry_ms: None,
        expected_previous_contract_address,
    }
}

#[test]
fn commit_contract_deployment_enforces_cas_derivation_and_protected_rotation() {
    testing_transaction!(state, header, block, stx);
    Register::account(Account::new(ALICE_ID.clone()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    grant_contract_lifecycle_authority(&mut stx, &ALICE_ID);
    stx.world.add_account_permission(
        &ALICE_ID,
        Permission::from(executor_permission::account::CanManageAccountAlias {
            scope: executor_permission::account::AccountAliasPermissionScope::Dataspace(
                DataSpaceId::UNIVERSAL,
            ),
        }),
    );

    let (artifact, manifest) = minimal_contract_artifact();
    let code_hash = manifest.code_hash.unwrap();
    scode::RegisterSmartContractBytes {
        code_hash,
        code: artifact,
    }
    .execute(&ALICE_ID, &mut stx)
    .unwrap();
    scode::RegisterSmartContractCode {
        manifest: manifest.signed(&ALICE_KEYPAIR),
    }
    .execute(&ALICE_ID, &mut stx)
    .unwrap();
    stx.apply();
    let mut stx = block.transaction();

    let alias: ContractAlias = "payments::universal".parse().unwrap();
    let address_at_nonce_0 = ContractAddress::derive(
        dm_account::address::chain_discriminant(),
        &ALICE_ID,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap();
    let address_at_nonce_1 = ContractAddress::derive(
        dm_account::address::chain_discriminant(),
        &ALICE_ID,
        1,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap();

    let error = contract_deployment(
        0,
        address_at_nonce_1.clone(),
        code_hash,
        alias.clone(),
        None,
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap_err();
    assert_isi_error_with_context(
        error,
        "does not match authority",
        "unexpected wrong-address error",
    );

    let wrong_dataspace_address = ContractAddress::derive(
        dm_account::address::chain_discriminant(),
        &ALICE_ID,
        0,
        DataSpaceId::new(7),
    )
    .unwrap();
    let error = contract_deployment(0, wrong_dataspace_address, code_hash, alias.clone(), None)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert_isi_error_contains(error, "dataspace must match");
    assert!(
        stx.world
            .contract_instances
            .get(&address_at_nonce_0)
            .is_none()
            && stx
                .world
                .contract_instances
                .get(&address_at_nonce_1)
                .is_none()
    );

    contract_deployment(
        0,
        address_at_nonce_0.clone(),
        code_hash,
        alias.clone(),
        None,
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();
    assert_eq!(
        stx.world.contract_instances.get(&address_at_nonce_0),
        Some(&code_hash)
    );
    assert_eq!(
        stx.world.contract_address_by_alias_at(&alias, 0),
        Some(address_at_nonce_0.clone())
    );

    let nonce_key: Name = dm_contract::CONTRACT_DEPLOY_NONCE_METADATA_KEY
        .parse()
        .unwrap();
    let stored_nonce = stx
        .world
        .account(&ALICE_ID)
        .unwrap()
        .metadata()
        .get(&nonce_key)
        .unwrap()
        .clone()
        .try_into_any_norito::<u64>()
        .unwrap();
    assert_eq!(stored_nonce, 1);

    let error = contract_deployment(
        1,
        address_at_nonce_1.clone(),
        code_hash,
        alias.clone(),
        None,
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap_err();
    assert_isi_error_contains(error, "stale contract alias target");
    assert_eq!(
        stx.world.contract_address_by_alias_at(&alias, 0),
        Some(address_at_nonce_0.clone())
    );

    protect_governance_namespace(&mut stx, "universal");
    let rotation = contract_deployment(
        1,
        address_at_nonce_1.clone(),
        code_hash,
        alias.clone(),
        Some(address_at_nonce_0.clone()),
    );
    let error = rotation.clone().execute(&ALICE_ID, &mut stx).unwrap_err();
    assert_isi_error_contains(error, "CanEnactGovernance");
    assert_eq!(
        stx.world.contract_address_by_alias_at(&alias, 0),
        Some(address_at_nonce_0.clone())
    );

    stx.world.add_account_permission(
        &ALICE_ID,
        Permission::from(executor_permission::governance::CanEnactGovernance),
    );
    rotation.clone().execute(&ALICE_ID, &mut stx).unwrap();
    assert!(
        stx.world
            .contract_instances
            .get(&address_at_nonce_0)
            .is_none(),
        "the exact prior alias target must be deactivated"
    );
    assert_eq!(
        stx.world.contract_instances.get(&address_at_nonce_1),
        Some(&code_hash)
    );
    assert_eq!(
        stx.world.contract_address_by_alias_at(&alias, 0),
        Some(address_at_nonce_1.clone())
    );

    let error = rotation.execute(&ALICE_ID, &mut stx).unwrap_err();
    assert_isi_error_with_context(
        error,
        "stale contract deployment nonce",
        "unexpected stale deployment error",
    );
    assert_eq!(
        stx.world.contract_address_by_alias_at(&alias, 0),
        Some(address_at_nonce_1)
    );
}

#[test]
fn activate_contract_instance_requires_governance_for_protected_namespace() {
    testing_transaction!(state, header, block, stx);
    Register::account(Account::new(ALICE_ID.clone()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    protect_governance_namespace(&mut stx, "universal");
    grant_contract_lifecycle_authority(&mut stx, &ALICE_ID);

    let code_hash = Hash::new(b"protected-contract");
    let manifest = ContractManifest {
        seiyaku_name: None,
        code_hash: Some(code_hash),
        abi_hash: None,
        compiler_fingerprint: None,
        features_bitmap: None,
        access_set_hints: None,
        entrypoints: None,
        states: None,
        kotoba: None,
        error_codes: None,
        provenance: None,
    };
    stx.world.contract_manifests.insert(code_hash, manifest);

    let contract_address = ContractAddress::derive(
        dm_account::address::chain_discriminant(),
        &ALICE_ID,
        1,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap();

    let err = scode::ActivateContractInstance {
        contract_address,
        code_hash,
    }
    .execute(&ALICE_ID, &mut stx)
    .unwrap_err();

    assert_isi_error_with_context(
        err,
        "CanEnactGovernance",
        "unexpected protected-namespace error",
    );
}

#[test]
fn register_domain_rejects_missing_endorsement_when_required() {
    let mut state = state_for_testing(World::default());
    state.nexus.get_mut().enabled = true;
    state.nexus.get_mut().endorsement.quorum = 1;
    state.nexus.get_mut().endorsement.committee_keys = vec!["noop".to_string()];

    let header = test_block_header(5);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    seed_domain_name_lease_tx(&mut stx.world, &ALICE_ID, &domain_id);
    let err = Register::domain(Domain::new(domain_id))
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert_isi_error_with_context(err, "domain endorsement required", "unexpected error");
}

#[test]
fn domain_endorsement_with_valid_scope_is_recorded() {
    let mut state = state_for_testing(World::default());
    let kp_a = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let kp_b = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    state.nexus.get_mut().enabled = true;
    state.nexus.get_mut().endorsement.quorum = 2;
    state.nexus.get_mut().endorsement.committee_keys =
        vec![kp_a.public_key().to_string(), kp_b.public_key().to_string()];

    let header = test_block_header(7);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    install_endorsement_keys(&mut stx, &[kp_a.clone(), kp_b.clone()]);

    let domain_id: DomainId = DomainId::try_new("endorse-me", "universal").unwrap();
    let scope = DomainEndorsementScope {
        dataspace: None,
        block_start: Some(stx.block_height()),
        block_end: Some(stx.block_height().saturating_add(3)),
    };
    let endorsement = make_endorsement(
        &domain_id,
        "default",
        stx.block_height(),
        stx.block_height().saturating_add(5),
        scope,
        &[kp_a, kp_b],
    );
    let mut metadata = Metadata::default();
    let key: Name = "endorsement".parse().unwrap();
    metadata.insert(key, Json::new(endorsement.clone()));

    Register::domain(Domain::new(domain_id.clone()).with_metadata(metadata))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let recorded = stx
        .world
        .domain_endorsements
        .get(&endorsement.body_hash())
        .unwrap();
    assert_eq!(recorded.accepted_at_height, stx.block_height());
    let index = stx
        .world
        .domain_endorsements_by_domain
        .get(&domain_id)
        .cloned()
        .unwrap_or_default();
    assert!(
        index.contains(&endorsement.body_hash()),
        "endorsement hash must be indexed by domain"
    );
}

#[test]
fn domain_endorsement_rejects_window_and_dataspace_mismatch() {
    let mut state = state_for_testing(World::default());
    let kp = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    state.nexus.get_mut().enabled = true;
    state.nexus.get_mut().endorsement.quorum = 1;
    state.nexus.get_mut().endorsement.committee_keys = vec![kp.public_key().to_string()];

    let header = test_block_header(9);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    install_endorsement_keys(&mut stx, std::slice::from_ref(&kp));

    let domain_id: DomainId = DomainId::try_new("scope-check", "universal").unwrap();
    let late_scope = DomainEndorsementScope {
        dataspace: None,
        block_start: Some(stx.block_height().saturating_add(2)),
        block_end: Some(stx.block_height().saturating_add(4)),
    };
    let late_endorsement = make_endorsement(
        &domain_id,
        "default",
        stx.block_height(),
        stx.block_height().saturating_add(10),
        late_scope,
        std::slice::from_ref(&kp),
    );
    let mut metadata = Metadata::default();
    let key: Name = "endorsement".parse().unwrap();
    metadata.insert(key.clone(), Json::new(late_endorsement.clone()));
    let err = Register::domain(Domain::new(domain_id.clone()).with_metadata(metadata))
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert_isi_error_with_context(err, "outside declared block window", "unexpected message");

    let mut metadata = Metadata::default();
    let scope = DomainEndorsementScope {
        dataspace: Some(DataSpaceId::new(99)),
        block_start: Some(stx.block_height()),
        block_end: Some(stx.block_height().saturating_add(5)),
    };
    let ds_endorsement = make_endorsement(
        &domain_id,
        "default",
        stx.block_height(),
        stx.block_height().saturating_add(10),
        scope,
        &[kp],
    );
    metadata.insert(key, Json::new(ds_endorsement));
    let err = Register::domain(Domain::new(domain_id).with_metadata(metadata))
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert_isi_error_with_context(
        err,
        "dataspace",
        "unexpected message for dataspace rejection",
    );
}
