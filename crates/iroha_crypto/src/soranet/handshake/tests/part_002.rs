fn simulate_fixture(
    client_capabilities: &[u8],
    relay_capabilities: &[u8],
    descriptor_commit: &[u8],
    client_nonce: &[u8],
    relay_nonce: &[u8],
) -> SimulationResult {
    let (client_static_sk, relay_static_sk) = sample_static_keys();
    simulate_handshake(&SimulationParams {
        client_capabilities,
        relay_capabilities,
        client_static_sk: &client_static_sk,
        relay_static_sk: &relay_static_sk,
        resume_hash: None,
        descriptor_commit,
        client_nonce,
        relay_nonce,
        kem_id: 1,
        sig_id: 1,
    })
    .expect("simulate")
}

#[test]
fn process_client_hello_reports_constant_rate_warning() {
    let mut client_params = RuntimeParams::soranet_defaults();
    let mut client_entries =
        parse_capabilities(client_params.client_capabilities).expect("parse defaults");
    client_entries.push(CapabilityTlv {
        ty: CAPABILITY_CONSTANT_RATE,
        value: vec![0x01, 0x01],
        required: true,
    });
    client_entries.sort_by_key(|cap| cap.ty);
    let client_cap_bytes = encode_capabilities(&client_entries).expect("encode client caps");
    client_params.client_capabilities = &client_cap_bytes;
    let mut expected_relay_entries =
        parse_capabilities(client_params.relay_capabilities).expect("parse relay defaults");
    expected_relay_entries.push(CapabilityTlv {
        ty: CAPABILITY_CONSTANT_RATE,
        value: vec![0x01, 0x01],
        required: true,
    });
    expected_relay_entries.sort_by_key(|cap| cap.ty);
    let expected_relay_caps =
        encode_capabilities(&expected_relay_entries).expect("encode relay caps");
    client_params.relay_capabilities = &expected_relay_caps;

    let mut rng_client = StdRng::seed_from_u64(31);
    let (client_hello, _client_state) =
        build_client_hello(&client_params, &mut rng_client).expect("client hello");

    let relay_keys = checked_random_keypair();
    let mut rng_relay = StdRng::seed_from_u64(32);
    let relay_params = RuntimeParams::soranet_defaults();

    match process_client_hello(&client_hello, &relay_params, &relay_keys, &mut rng_relay) {
        Err(HarnessError::Downgrade { warnings, .. }) => {
            assert!(
                warnings
                    .iter()
                    .any(|warn| warn.capability_type == CAPABILITY_CONSTANT_RATE
                        && warn.message.contains("snnet.constant_rate")),
                "expected downgrade warning mentioning snnet.constant_rate: {warnings:?}"
            );
        }
        Err(err) => panic!("expected downgrade error, got {err:?}"),
        Ok(_) => panic!("expected downgrade when constant-rate is missing"),
    }
}

#[test]
fn client_handle_relay_hello_rejects_descriptor_commit_mismatch() {
    let defaults = RuntimeParams::soranet_defaults();
    let mut rng_client = StdRng::seed_from_u64(5);
    let (client_hello, client_state) =
        build_client_hello(&defaults, &mut rng_client).expect("client hello");

    let mut altered_descriptor = *defaults
        .descriptor_commit
        .first()
        .expect("non-empty descriptor");
    altered_descriptor ^= 0xFF;
    let mut bad_descriptor = defaults.descriptor_commit.to_vec();
    bad_descriptor[0] = altered_descriptor;

    let bad_params = RuntimeParams {
        descriptor_commit: &bad_descriptor,
        client_capabilities: defaults.client_capabilities,
        relay_capabilities: defaults.relay_capabilities,
        kem_id: defaults.kem_id,
        sig_id: defaults.sig_id,
        resume_hash: defaults.resume_hash,
    };

    let relay_keys = checked_random_keypair();
    let mut rng_relay = StdRng::seed_from_u64(6);
    let (relay_hello, _relay_state) =
        process_client_hello(&client_hello, &bad_params, &relay_keys, &mut rng_relay)
            .expect("relay hello");

    let client_keys = checked_random_keypair();

    match client_handle_relay_hello(
        client_state,
        &relay_hello,
        &client_keys,
        &defaults,
        &mut rng_client,
    ) {
        Err(HarnessError::Validation(message)) => {
            assert!(
                message.contains("descriptor"),
                "expected descriptor mismatch message, got {message}"
            );
        }
        Err(err) => panic!("expected descriptor mismatch, got {err:?}"),
        Ok(_) => panic!("expected descriptor mismatch, got Ok"),
    }
}

#[test]
fn process_client_hello_rejects_resume_hash_mismatch() {
    let defaults = RuntimeParams::soranet_defaults();
    let resume_a =
        hex_literal::hex!("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff");
    let resume_b =
        hex_literal::hex!("ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100");

    let client_params = RuntimeParams {
        descriptor_commit: defaults.descriptor_commit,
        client_capabilities: defaults.client_capabilities,
        relay_capabilities: defaults.relay_capabilities,
        kem_id: defaults.kem_id,
        sig_id: defaults.sig_id,
        resume_hash: Some(&resume_a),
    };
    let mismatched_params = RuntimeParams {
        descriptor_commit: defaults.descriptor_commit,
        client_capabilities: defaults.client_capabilities,
        relay_capabilities: defaults.relay_capabilities,
        kem_id: defaults.kem_id,
        sig_id: defaults.sig_id,
        resume_hash: Some(&resume_b),
    };
    let absent_params = RuntimeParams {
        descriptor_commit: defaults.descriptor_commit,
        client_capabilities: defaults.client_capabilities,
        relay_capabilities: defaults.relay_capabilities,
        kem_id: defaults.kem_id,
        sig_id: defaults.sig_id,
        resume_hash: None,
    };

    let mut rng_client = StdRng::seed_from_u64(7);
    let (client_hello, _client_state) =
        build_client_hello(&client_params, &mut rng_client).expect("client hello");
    let relay_keys = checked_random_keypair();

    let mut rng_relay = StdRng::seed_from_u64(8);
    match process_client_hello(
        &client_hello,
        &mismatched_params,
        &relay_keys,
        &mut rng_relay,
    ) {
        Err(HarnessError::Validation(message)) => {
            assert!(
                message.contains("resume hash mismatch"),
                "unexpected message: {message}"
            );
        }
        Err(err) => panic!("expected resume mismatch, got {err:?}"),
        Ok(_) => panic!("expected resume mismatch, got Ok"),
    }

    let mut rng_relay = StdRng::seed_from_u64(9);
    match process_client_hello(&client_hello, &absent_params, &relay_keys, &mut rng_relay) {
        Err(HarnessError::Validation(message)) => {
            assert!(
                message.contains("unexpected resume hash"),
                "unexpected message: {message}"
            );
        }
        Err(err) => panic!("expected unexpected resume hash error, got {err:?}"),
        Ok(_) => panic!("expected unexpected resume hash error, got Ok"),
    }
}

#[test]
fn simulate_handshake_produces_transcript_hash() {
    let client_caps = DEFAULT_CLIENT_CAPABILITIES.to_vec();
    let relay_caps = DEFAULT_RELAY_CAPABILITIES.to_vec();
    let descriptor_commit =
        decode_hex("76d0f4f511391e6548e6f9c80f30ed61c4cbbb98b5ecec922d8af67233f21f1f")
            .expect("descriptor");
    let client_nonce =
        decode_hex("2c1f64028dbe42410d1921cd9a316bed4f8f5b52ffb62b4dcaf149048393ca8a")
            .expect("client nonce");
    let relay_nonce =
        decode_hex("d5f4f2f9c2b1a39e88bbd3c0a4f9e178d93e7bfacaf0c3e872b712f4a341c9de")
            .expect("relay nonce");
    let result = simulate_fixture(
        &client_caps,
        &relay_caps,
        &descriptor_commit,
        &client_nonce,
        &relay_nonce,
    );

    let expected = TranscriptInputs {
        descriptor_commit: &descriptor_commit,
        client_nonce: &client_nonce,
        relay_nonce: &relay_nonce,
        capability_bytes: &client_caps,
        kem_id: 1,
        sig_id: 1,
        handshake_suite: HandshakeSuite::Nk2Hybrid,
        resume_hash: None,
    }
    .compute_hash()
    .expect("transcript hash");
    assert_eq!(result.transcript_hash, expected);
    assert_eq!(result.handshake_suite, HandshakeSuite::Nk2Hybrid);
    assert!(result.warnings.is_empty());
    assert_eq!(result.telemetry_payloads.len(), 1);
    assert_eq!(result.handshake_steps.len(), 2);
    assert_eq!(result.handshake_steps[0].note, STEP_NOTE_HYBRID_INIT);
    assert_eq!(result.handshake_steps[1].note, STEP_NOTE_HYBRID_RESPONSE);
}

#[test]
fn simulate_handshake_negotiates_nk2_hybrid_suite() {
    let client_caps = capabilities_with_suites(
        &DEFAULT_CLIENT_CAPABILITIES,
        &[HandshakeSuite::Nk2Hybrid],
        false,
    );
    let relay_caps = capabilities_with_suites(
        &DEFAULT_RELAY_CAPABILITIES,
        &[HandshakeSuite::Nk2Hybrid],
        false,
    );
    let descriptor_commit = DEFAULT_DESCRIPTOR_COMMIT.to_vec();
    let client_nonce =
        decode_hex("1f2e3d4c5b6a79888796a5b4c3d2e1f00112233445566778899aabbccddeeff0")
            .expect("client nonce");
    let relay_nonce =
        decode_hex("2b64a7e5c1d3f4b2a9c8d7e6f5a4132233445566778899aabbccddeeff001122")
            .expect("relay nonce");
    let result = simulate_fixture(
        &client_caps,
        &relay_caps,
        &descriptor_commit,
        &client_nonce,
        &relay_nonce,
    );

    assert_eq!(result.handshake_suite, HandshakeSuite::Nk2Hybrid);
    assert!(result.warnings.is_empty());
    assert_eq!(result.handshake_steps.len(), 2);
    assert_eq!(result.handshake_steps[0].note, STEP_NOTE_HYBRID_INIT);
    assert_eq!(result.handshake_steps[1].note, STEP_NOTE_HYBRID_RESPONSE);
    assert_eq!(result.telemetry_payloads.len(), 1);
}

#[test]
fn simulate_handshake_negotiates_nk3_forward_secure_suite() {
    let client_caps = capabilities_with_suites(
        &DEFAULT_CLIENT_CAPABILITIES,
        &[
            HandshakeSuite::Nk3PqForwardSecure,
            HandshakeSuite::Nk2Hybrid,
        ],
        false,
    );
    let relay_caps = capabilities_with_suites(
        &DEFAULT_RELAY_CAPABILITIES,
        &[
            HandshakeSuite::Nk3PqForwardSecure,
            HandshakeSuite::Nk2Hybrid,
        ],
        false,
    );
    let descriptor_commit = DEFAULT_DESCRIPTOR_COMMIT.to_vec();
    let client_nonce =
        decode_hex("3c2b1a09180706050403020100112233445566778899aabbccddeeff00112233")
            .expect("client nonce");
    let relay_nonce =
        decode_hex("445566778899aabbccddeeff00112233445566778899aabbccddeeff10213254")
            .expect("relay nonce");
    let result = simulate_fixture(
        &client_caps,
        &relay_caps,
        &descriptor_commit,
        &client_nonce,
        &relay_nonce,
    );

    assert_eq!(result.handshake_suite, HandshakeSuite::Nk3PqForwardSecure);
    assert!(result.warnings.is_empty());
    assert_eq!(result.handshake_steps.len(), 2);
    assert_eq!(result.handshake_steps[0].note, STEP_NOTE_PQFS_COMMIT);
    assert_eq!(result.handshake_steps[1].note, STEP_NOTE_PQFS_RESPONSE);
    assert_eq!(result.telemetry_payloads.len(), 1);
}

#[test]
fn simulate_handshake_surfaces_warnings() {
    let client_caps = decode_hex(
        "0101000201010102000201010104000284050202000200047f100004deadbeef7f110004cafebabe",
    )
    .expect("client hex");
    let relay_caps = decode_hex(
            "0102000201010103002076d0f4f511391e6548e6f9c80f30ed61c4cbbb98b5ecec922d8af67233f21f1f01040002840502010001010202000200047f1300040badc0de",
        )
        .expect("relay hex");
    let descriptor_commit =
        decode_hex("76d0f4f511391e6548e6f9c80f30ed61c4cbbb98b5ecec922d8af67233f21f1f")
            .expect("descriptor");
    let client_nonce =
        decode_hex("1f2e3d4c5b6a79888796a5b4c3d2e1f00112233445566778899aabbccddeeff0")
            .expect("client nonce");
    let relay_nonce =
        decode_hex("2b64a7e5c1d3f4b2a9c8d7e6f5a4132233445566778899aabbccddeeff001122")
            .expect("relay nonce");
    let result = simulate_fixture(
        &client_caps,
        &relay_caps,
        &descriptor_commit,
        &client_nonce,
        &relay_nonce,
    );

    assert_eq!(result.warnings.len(), 1);
    assert_eq!(result.warnings[0].capability_type, 0x0101);
    assert!(result.warnings[0].message.contains("snnet.pqkem"));
    assert_eq!(result.telemetry_payloads.len(), 1);
}

#[test]
fn simulation_report_json_renders_expected_fields() {
    let client_caps = decode_hex(
        "0101000201010102000201010104000284050202000200047f100004deadbeef7f110004cafebabe",
    )
    .expect("client hex");
    let relay_caps = decode_hex(
            "0101000201010102000201010103002076d0f4f511391e6548e6f9c80f30ed61c4cbbb98b5ecec922d8af67233f21f1f01040002840502010001010202000200047f12000412345678",
        )
        .expect("relay hex");
    let descriptor_commit =
        decode_hex("76d0f4f511391e6548e6f9c80f30ed61c4cbbb98b5ecec922d8af67233f21f1f")
            .expect("descriptor");
    let client_nonce =
        decode_hex("2c1f64028dbe42410d1921cd9a316bed4f8f5b52ffb62b4dcaf149048393ca8a")
            .expect("client nonce");
    let relay_nonce =
        decode_hex("d5f4f2f9c2b1a39e88bbd3c0a4f9e178d93e7bfacaf0c3e872b712f4a341c9de")
            .expect("relay nonce");
    let result = simulate_fixture(
        &client_caps,
        &relay_caps,
        &descriptor_commit,
        &client_nonce,
        &relay_nonce,
    );

    let json = simulation_report_json(&result, None).expect("json");
    let value: Value = norito::json::from_str(&json).expect("json parse");
    let transcript_hash = value
        .get("transcript_hash_hex")
        .and_then(Value::as_str)
        .expect("transcript hash");
    assert_eq!(transcript_hash.len(), 64);
    assert!(transcript_hash.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert_eq!(
        value.get("handshake_suite").and_then(Value::as_str),
        Some("nk2.hybrid.v1")
    );
    assert!(value.get("client_capabilities").is_some());
    assert!(value.get("relay_capabilities").is_some());
    assert!(value.get("handshake_steps").is_some());
}

#[test]
fn simulation_report_json_filters_warnings() {
    let client_caps = decode_hex(
        "0101000201010102000201010104000284050202000200047f100004deadbeef7f110004cafebabe",
    )
    .expect("client hex");
    let relay_caps = decode_hex(
            "0102000201010103002076d0f4f511391e6548e6f9c80f30ed61c4cbbb98b5ecec922d8af67233f21f1f01040002840502010001010202000200047f1300040badc0de",
        )
        .expect("relay hex");
    let descriptor_commit =
        decode_hex("76d0f4f511391e6548e6f9c80f30ed61c4cbbb98b5ecec922d8af67233f21f1f")
            .expect("descriptor");
    let client_nonce =
        decode_hex("1f2e3d4c5b6a79888796a5b4c3d2e1f00112233445566778899aabbccddeeff0")
            .expect("client nonce");
    let relay_nonce =
        decode_hex("2b64a7e5c1d3f4b2a9c8d7e6f5a4132233445566778899aabbccddeeff001122")
            .expect("relay nonce");
    let result = simulate_fixture(
        &client_caps,
        &relay_caps,
        &descriptor_commit,
        &client_nonce,
        &relay_nonce,
    );

    let json = simulation_report_json(&result, Some(&[0x0202])).expect("json");
    let value: Value = norito::json::from_str(&json).expect("json parse");
    assert!(value["warnings"].as_array().unwrap().is_empty());
}

#[test]
fn suite_key_schedule_uses_distinct_domains() {
    let transcript = [0xAA; 32];
    let primary = [0x11; 32];
    let forward = [0x22; 32];
    let (nk2_session, nk2_confirm) = derive_session_key_and_confirmation(SessionKeyInputs {
        suite: HandshakeSuite::Nk2Hybrid,
        transcript_hash: &transcript,
        primary_shared: &primary,
        forward_shared: None,
    })
    .expect("nk2 schedule");

    let (nk3_session, nk3_confirm) = derive_session_key_and_confirmation(SessionKeyInputs {
        suite: HandshakeSuite::Nk3PqForwardSecure,
        transcript_hash: &transcript,
        primary_shared: &primary,
        forward_shared: Some(&forward),
    })
    .expect("nk3 schedule");

    assert_ne!(nk2_session.payload(), nk3_session.payload());
    assert_ne!(nk2_confirm, nk3_confirm);
}

#[test]
fn session_key_hkdf_length_prefixes_ikm_parts() {
    let transcript = [0xA5; 32];
    let expand = |parts: &[&[u8]]| {
        let hk = hkdf_sha3_256_from_ikm_parts(Some(&transcript), parts)
            .expect("length-prefixed HKDF input derives");
        let mut out = vec![0_u8; 32];
        hk.expand(b"soranet.handshake.test", &mut out)
            .expect("fixed test output length");
        out
    };

    let left_parts: [&[u8]; 2] = [b"ab".as_ref(), b"c".as_ref()];
    let right_parts: [&[u8]; 2] = [b"a".as_ref(), b"bc".as_ref()];
    let left = expand(&left_parts);
    let duplicate_left = expand(&left_parts);
    let right = expand(&right_parts);

    assert_eq!(left, duplicate_left);
    assert_ne!(left, right);
}

#[test]
fn nk3_key_schedule_requires_forward_secret() {
    let transcript = [0xAB; 32];
    let primary = [0xCD; 32];

    let err = match derive_session_key_and_confirmation(SessionKeyInputs {
        suite: HandshakeSuite::Nk3PqForwardSecure,
        transcript_hash: &transcript,
        primary_shared: &primary,
        forward_shared: None,
    }) {
        Ok(_) => panic!("nk3 schedule without forward secret must error"),
        Err(err) => err,
    };

    match err {
        HarnessError::Validation(message) => assert!(
            message.contains("forward-secure"),
            "unexpected error message: {message}"
        ),
        other => panic!("unexpected error {other:?}"),
    }
}
