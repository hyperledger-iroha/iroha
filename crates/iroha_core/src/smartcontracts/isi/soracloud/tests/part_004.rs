#[test]
fn fhe_input_admission_backend_rejects_verifier_record_gas_schedule_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let vk_box = sample_fhe_input_admission_unchecked_vk_box();
    let (vk_id, vk_commitment) = install_fhe_input_admission_verifier_record(&mut stx, vk_box);
    stx.world
        .verifying_keys
        .get_mut(&vk_id)
        .expect_value()
        .gas_schedule_id = Some("wrong_input_admission_gas".to_string());

    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/input-backend-gas-schedule";
    let payload = sample_fhe_payload(b"alice", b"seed-proof-backend-gas-schedule");
    let governance_tx_hash = Hash::new(b"gov-fhe-input-proof-backend-gas-schedule");
    let residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    let mut admission_proof = sample_fhe_input_admission_proof(
        &service_name,
        &binding_name,
        state_key,
        &payload,
        governance_tx_hash,
        residual_bound,
    );
    let original_attachment = admission_proof.proof.clone();
    let mut envelope = proof_attachment_envelope(&original_attachment).expect_value();
    envelope.vk_hash = vk_commitment;
    admission_proof.proof = sample_attachment_with_envelope(&original_attachment, &envelope);

    let err = verify_soracloud_fhe_input_admission_backend(
        &admission_proof.proof,
        admission_proof.statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invariant_contains(err, "gas_schedule_id mismatch");
    Ok(())
}

fn sample_fhe_input_ref(state_key: &str, payload: &[u8]) -> FheJobInputRefV1 {
    FheJobInputRefV1 {
        state_key: state_key.to_string(),
        payload_bytes: NonZeroU64::new(u64::try_from(payload.len()).expect_value()).expect_value(),
        commitment: Hash::new(payload),
    }
}

fn sample_fhe_policy() -> FheExecutionPolicyV1 {
    FheExecutionPolicyV1 {
        schema_version: iroha_data_model::soracloud::FHE_EXECUTION_POLICY_VERSION_V1,
        policy_name: "analytics".parse().expect_value(),
        param_set: "bfv-default".parse().expect_value(),
        param_set_version: NonZeroU32::new(1).expect_value(),
        evaluation_key_digest: sample_bfv_evaluation_key_digest(),
        evaluation_key_refresh_transcript_digest: sample_bfv_refresh_transcript_digest(),
        refresh_transcript_mode: BfvRefreshTranscriptModeV1::ExactLift,
        public_key_proof_statement_digest: Some(sample_bfv_public_key_proof_statement_digest()),
        bootstrap_key_zero_refresh_proof_statement_digest: Some(
            sample_bfv_bootstrap_key_proof_statement_digest(),
        ),
        full_bootstrap_material_proof_statement_digest: None,
        full_bootstrap_release_audit_package: None,
        full_bootstrap_release_audit_package_digest: None,
        full_bootstrap_release_audit_trusted_reviewer_id: None,
        full_bootstrap_release_audit_trusted_reviewer_public_key: None,
        max_ciphertext_bytes: NonZeroU64::new(131_072).expect_value(),
        max_plaintext_bytes: NonZeroU64::new(512).expect_value(),
        max_input_ciphertexts: NonZeroU16::new(4).expect_value(),
        max_output_ciphertexts: NonZeroU16::new(1).expect_value(),
        max_multiplication_depth: NonZeroU16::new(1).expect_value(),
        max_rotation_count: NonZeroU32::new(16).expect_value(),
        max_bootstrap_count: 1,
        rounding_mode: FheDeterministicRoundingModeV1::NearestTiesToEven,
    }
}

fn sample_fhe_job(inputs: Vec<FheJobInputRefV1>) -> FheJobSpecV1 {
    FheJobSpecV1 {
        schema_version: iroha_data_model::soracloud::FHE_JOB_SPEC_VERSION_V1,
        job_id: "job-1".to_string(),
        policy_name: "analytics".parse().expect_value(),
        param_set: "bfv-default".parse().expect_value(),
        param_set_version: NonZeroU32::new(1).expect_value(),
        operation: FheJobOperationV1::Add,
        inputs,
        output_state_key: "/state/private/output-1".to_string(),
        requested_multiplication_depth: 0,
        rotation_steps: 0,
        bootstrap_count: 0,
    }
}

const SORACLOUD_BFV_OPERATION_VECTOR_SET: &str = "soracloud-bfv-operation-v1";

fn shared_bfv_fixture() -> norito::json::Value {
    let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/soracloud/bfv_identifier_vectors_v1.json");
    let fixture = std::fs::read_to_string(&fixture_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", fixture_path.display()));
    norito::json::from_str(&fixture)
        .unwrap_or_else(|err| panic!("failed to parse {}: {err}", fixture_path.display()))
}

fn shared_identifier_receipt_fixture() -> norito::json::Value {
    let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/soracloud/identifier_receipt_vectors_v1.json");
    let fixture = std::fs::read_to_string(&fixture_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", fixture_path.display()));
    norito::json::from_str(&fixture)
        .unwrap_or_else(|err| panic!("failed to parse {}: {err}", fixture_path.display()))
}

fn shared_fhe_governance_bundle_fixture() -> FheGovernanceBundleV1 {
    let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/soracloud/fhe_governance_bundle_v1.json");
    let fixture = std::fs::read_to_string(&fixture_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", fixture_path.display()));
    norito::json::from_str(&fixture)
        .unwrap_or_else(|err| panic!("failed to parse {}: {err}", fixture_path.display()))
}

fn fixture_get<'a>(value: &'a norito::json::Value, field: &str) -> &'a norito::json::Value {
    value
        .get(field)
        .unwrap_or_else(|| panic!("fixture field `{field}` is missing"))
}

fn fixture_str<'a>(value: &'a norito::json::Value, field: &str) -> &'a str {
    fixture_get(value, field)
        .as_str()
        .unwrap_or_else(|| panic!("fixture field `{field}` must be a string"))
}

fn fixture_u64_value(value: &norito::json::Value, field: &str) -> u64 {
    if let Some(value) = value.as_u64() {
        return value;
    }
    value
        .as_str()
        .unwrap_or_else(|| {
            panic!("fixture field `{field}` must be an unsigned integer or decimal string")
        })
        .parse::<u64>()
        .unwrap_or_else(|err| panic!("fixture field `{field}` must fit u64: {err}"))
}

fn fixture_u64(value: &norito::json::Value, field: &str) -> u64 {
    fixture_u64_value(fixture_get(value, field), field)
}

fn fixture_u64_array(value: &norito::json::Value, field: &str) -> Vec<u64> {
    fixture_array(value, field)
        .iter()
        .enumerate()
        .map(|(index, value)| fixture_u64_value(value, &format!("{field}[{index}]")))
        .collect()
}

fn fixture_str_array<'a>(value: &'a norito::json::Value, field: &str) -> Vec<&'a str> {
    fixture_array(value, field)
        .iter()
        .enumerate()
        .map(|(index, value)| {
            value
                .as_str()
                .unwrap_or_else(|| panic!("fixture field `{field}[{index}]` must be a string"))
        })
        .collect()
}

fn fixture_array<'a>(value: &'a norito::json::Value, field: &str) -> &'a [norito::json::Value] {
    fixture_get(value, field)
        .as_array()
        .unwrap_or_else(|| panic!("fixture field `{field}` must be an array"))
}

fn fixture_operation_vectors(root: &norito::json::Value) -> &norito::json::Value {
    let operation_vectors = fixture_get(root, "operation_vectors");
    assert_eq!(
        fixture_str(operation_vectors, "vector_set"),
        SORACLOUD_BFV_OPERATION_VECTOR_SET
    );
    operation_vectors
}

fn assert_bfv_policy_identity_fixture(root: &norito::json::Value) {
    let policy = fixture_get(root, "policy");
    let owner_literal = fixture_str(policy, "owner");
    let owner = AccountId::parse_encoded(owner_literal).expect_value();
    assert_eq!(
        owner.canonical(),
        owner_literal,
        "BFV fixture owner must use its canonical I105 rendering"
    );

    let resolver_literal = fixture_str(policy, "resolver_public_key");
    let resolver = resolver_literal.parse::<PublicKey>().expect_value();
    assert_eq!(
        resolver.try_to_prefixed_string().expect_value(),
        resolver_literal,
        "BFV fixture resolver public key must use canonical prefixed multihash syntax"
    );
    assert_eq!(
        resolver.algorithm(),
        Algorithm::Ed25519,
        "BFV fixture resolver must use Ed25519"
    );
    assert_eq!(
        owner.account_id().try_signatory(),
        Some(&resolver),
        "BFV fixture owner must be controlled by the resolver public key"
    );

    let receipt_fixture = shared_identifier_receipt_fixture();
    assert_eq!(
        resolver_literal,
        fixture_str(&receipt_fixture, "resolver_public_key"),
        "BFV and receipt fixtures must reuse the deterministic resolver identity"
    );
}

fn assert_bfv_public_parameters_fixture(
    operation_vectors: &norito::json::Value,
    params: &BfvParameters,
    public_parameters: &BfvIdentifierPublicParameters,
) {
    let public_key_fixture = fixture_get(operation_vectors, "public_key");
    let encoded_public_key = norito::to_bytes(&public_parameters.public_key).expect_value();
    assert_eq!(
        fixture_u64(public_key_fixture, "expected_norito_bytes"),
        u64::try_from(encoded_public_key.len()).expect_value(),
        "public-key Norito byte length"
    );
    assert_eq!(
        fixture_str(public_key_fixture, "expected_sha256"),
        sha256_hex(&encoded_public_key),
        "public-key SHA-256"
    );

    let public_parameters_fixture = fixture_get(operation_vectors, "public_parameters");
    let encoded_public_parameters = norito::to_bytes(public_parameters).expect_value();
    assert_eq!(
        fixture_u64(public_parameters_fixture, "expected_norito_bytes"),
        u64::try_from(encoded_public_parameters.len()).expect_value(),
        "public-parameter Norito byte length"
    );
    assert_eq!(
        fixture_str(public_parameters_fixture, "expected_sha256"),
        sha256_hex(&encoded_public_parameters),
        "public-parameter SHA-256"
    );
    assert_eq!(
        fixture_u64(public_parameters_fixture, "polynomial_degree"),
        u64::from(params.polynomial_degree),
        "public-parameter polynomial degree"
    );
    assert_eq!(
        fixture_u64(public_parameters_fixture, "plaintext_modulus"),
        params.plaintext_modulus,
        "public-parameter plaintext modulus"
    );
    assert_eq!(
        fixture_u64(public_parameters_fixture, "ciphertext_modulus"),
        params.ciphertext_modulus,
        "public-parameter ciphertext modulus"
    );
    assert_eq!(
        fixture_u64(public_parameters_fixture, "decomposition_base_log"),
        u64::from(params.decomposition_base_log),
        "public-parameter decomposition base log"
    );
    assert_eq!(
        fixture_u64(public_parameters_fixture, "max_input_bytes"),
        u64::from(public_parameters.max_input_bytes),
        "public-parameter max input bytes"
    );

    let decoded_fixture = fixture_get(operation_vectors, "public_parameters_decoded");
    let decoded_parameters = fixture_get(decoded_fixture, "parameters");
    assert_eq!(
        fixture_u64(decoded_parameters, "polynomial_degree"),
        u64::from(params.polynomial_degree),
        "decoded public-parameter polynomial degree"
    );
    assert_eq!(
        fixture_u64(decoded_parameters, "plaintext_modulus"),
        params.plaintext_modulus,
        "decoded public-parameter plaintext modulus"
    );
    assert_eq!(
        fixture_u64(decoded_parameters, "ciphertext_modulus"),
        params.ciphertext_modulus,
        "decoded public-parameter ciphertext modulus"
    );
    assert_eq!(
        fixture_u64(decoded_parameters, "decomposition_base_log"),
        u64::from(params.decomposition_base_log),
        "decoded public-parameter decomposition base log"
    );
    let decoded_public_key = fixture_get(decoded_fixture, "public_key");
    assert_eq!(
        fixture_u64_array(decoded_public_key, "b"),
        public_parameters.public_key.b,
        "decoded public-key b polynomial"
    );
    assert_eq!(
        fixture_u64_array(decoded_public_key, "a"),
        public_parameters.public_key.a,
        "decoded public-key a polynomial"
    );
    assert_eq!(
        fixture_u64(decoded_fixture, "max_input_bytes"),
        u64::from(public_parameters.max_input_bytes),
        "decoded public-parameter max input bytes"
    );
    assert_eq!(
        fixture_str(decoded_fixture, "norito_length_encoding"),
        "compact-v1",
        "decoded public-parameter Norito length encoding"
    );
}

fn assert_bfv_rns_modulus_chain_fixture(
    operation_vectors: &norito::json::Value,
    params: &BfvParameters,
) {
    let chain_fixture = fixture_get(operation_vectors, "rns_modulus_chain");
    let chain = registered_bfv_rns_modulus_chain(params).expect_value();
    assert_eq!(
        fixture_u64_array(chain_fixture, "moduli"),
        chain.moduli,
        "RNS modulus-chain limbs"
    );
    assert_eq!(
        fixture_str(chain_fixture, "product"),
        chain.product().expect_value().to_string(),
        "RNS modulus-chain product"
    );
    assert_eq!(
        fixture_str(chain_fixture, "expected_digest_hex"),
        registered_bfv_rns_modulus_chain_digest(params)
            .expect_value()
            .to_string(),
        "RNS modulus-chain digest"
    );

    let polynomial_fixture = fixture_get(chain_fixture, "sample_polynomials");
    let lhs_coefficients = fixture_u64_array(polynomial_fixture, "lhs_coefficients");
    let rhs_coefficients = fixture_u64_array(polynomial_fixture, "rhs_coefficients");
    assert_eq!(
        lhs_coefficients,
        rns_sample_lhs_coefficients(params),
        "RNS fixture lhs sample coefficients"
    );
    assert_eq!(
        rhs_coefficients,
        rns_sample_rhs_coefficients(params),
        "RNS fixture rhs sample coefficients"
    );
    let lhs = chain
        .decompose_polynomial(params, &lhs_coefficients)
        .expect_value();
    let rhs = chain
        .decompose_polynomial(params, &rhs_coefficients)
        .expect_value();
    let lhs_reconstructed = u64_coefficients_to_u128(&lhs_coefficients);
    let rhs_reconstructed = u64_coefficients_to_u128(&rhs_coefficients);
    assert_rns_polynomial_fixture(
        fixture_get(polynomial_fixture, "lhs"),
        "lhs",
        params,
        &chain,
        &lhs,
        &lhs_reconstructed,
    );
    assert_rns_polynomial_fixture(
        fixture_get(polynomial_fixture, "rhs"),
        "rhs",
        params,
        &chain,
        &rhs,
        &rhs_reconstructed,
    );

    let added = chain.add_rns_polynomials(params, &lhs, &rhs).expect_value();
    let reconstructed_add = chain.reconstruct_polynomial(params, &added).expect_value();
    assert_rns_polynomial_fixture(
        fixture_get(polynomial_fixture, "sum"),
        "sum",
        params,
        &chain,
        &added,
        &reconstructed_add,
    );

    let multiplied = chain
        .multiply_rns_polynomials_negacyclic(params, &lhs, &rhs)
        .expect_value();
    let reconstructed_product = chain
        .reconstruct_polynomial(params, &multiplied)
        .expect_value();
    assert_rns_polynomial_fixture(
        fixture_get(polynomial_fixture, "negacyclic_product"),
        "negacyclic product",
        params,
        &chain,
        &multiplied,
        &reconstructed_product,
    );
}

fn assert_rns_polynomial_fixture(
    fixture: &norito::json::Value,
    label: &str,
    params: &BfvParameters,
    chain: &iroha_crypto::fhe_bfv::BfvRnsModulusChain,
    polynomial: &iroha_crypto::fhe_bfv::BfvRnsPolynomial,
    reconstructed: &[u128],
) {
    assert_eq!(
        fixture_u64(fixture, "coefficient_count"),
        u64::from(params.polynomial_degree),
        "{label} coefficient count"
    );
    assert_eq!(
        fixture_str(fixture, "reconstructed_sha256"),
        coefficient_u128_vector_sha256_hex(reconstructed),
        "{label} reconstructed coefficient SHA-256"
    );
    let limb_hashes = fixture_str_array(fixture, "residue_limb_sha256");
    assert_eq!(
        limb_hashes.len(),
        chain.moduli.len(),
        "{label} residue limb count"
    );
    for (index, (expected_hash, residues)) in limb_hashes
        .iter()
        .zip(&polynomial.residues_by_limb)
        .enumerate()
    {
        assert_eq!(
            *expected_hash,
            coefficient_vector_sha256_hex(residues),
            "{label} residue limb {index} SHA-256"
        );
    }
}

fn assert_bfv_evaluation_key_fixture(
    operation_vectors: &norito::json::Value,
    params: &BfvParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
) {
    let key_fixture = fixture_get(operation_vectors, "evaluation_key_bundle");
    let encoded_keys = norito::to_bytes(evaluation_keys).expect_value();
    assert_eq!(
        fixture_u64(key_fixture, "expected_norito_bytes"),
        u64::try_from(encoded_keys.len()).expect_value(),
        "evaluation-key Norito byte length"
    );
    assert_eq!(
        fixture_str(key_fixture, "expected_sha256"),
        sha256_hex(&encoded_keys),
        "evaluation-key Norito SHA-256"
    );
    assert_eq!(
        fixture_str(key_fixture, "expected_digest_hex"),
        evaluation_keys.digest(params).expect_value().to_string(),
        "evaluation-key domain-separated digest"
    );
    assert_eq!(
        fixture_u64(key_fixture, "decomposition_base_log"),
        u64::from(params.decomposition_base_log),
        "evaluation-key decomposition base log"
    );
    assert_eq!(
        fixture_u64(key_fixture, "decomposition_digit_count"),
        u64::try_from(evaluation_keys.relinearization_key.entries.len()).expect_value(),
        "evaluation-key decomposition digit count"
    );
    assert_eq!(
        fixture_u64(key_fixture, "relinearization_entry_count"),
        u64::try_from(evaluation_keys.relinearization_key.entries.len()).expect_value(),
        "relinearization entry count"
    );
    assert_eq!(
        fixture_u64(key_fixture, "rotation_key_count"),
        u64::try_from(evaluation_keys.rotation_keys.len()).expect_value(),
        "rotation key count"
    );
    assert_eq!(
        fixture_u64(key_fixture, "galois_key_count"),
        u64::try_from(evaluation_keys.galois_keys.len()).expect_value(),
        "Galois key count"
    );
    assert_eq!(
        fixture_str(key_fixture, "bootstrap_key_id"),
        evaluation_keys.bootstrap_key.as_ref().expect_value().key_id,
        "bootstrap key id"
    );

    let relinearization_fixtures = fixture_array(key_fixture, "relinearization_entries");
    assert_eq!(
        relinearization_fixtures.len(),
        evaluation_keys.relinearization_key.entries.len(),
        "relinearization entry fixture count"
    );
    for (index, (fixture, entry)) in relinearization_fixtures
        .iter()
        .zip(&evaluation_keys.relinearization_key.entries)
        .enumerate()
    {
        assert_eq!(
            fixture_u64(fixture, "index"),
            u64::try_from(index).expect_value(),
            "relinearization entry index"
        );
        assert_eq!(
            fixture_u64(fixture, "coefficient_count"),
            u64::from(params.polynomial_degree),
            "relinearization entry coefficient count"
        );
        assert_eq!(
            fixture_str(fixture, "b_sha256"),
            coefficient_vector_sha256_hex(&entry.b),
            "relinearization entry b SHA-256"
        );
        assert_eq!(
            fixture_str(fixture, "a_sha256"),
            coefficient_vector_sha256_hex(&entry.a),
            "relinearization entry a SHA-256"
        );
    }

    let galois_fixtures = fixture_array(operation_vectors, "galois_keys");
    assert_eq!(
        galois_fixtures.len(),
        evaluation_keys.galois_keys.len(),
        "Galois key fixture count"
    );
    for (fixture, key) in galois_fixtures.iter().zip(&evaluation_keys.galois_keys) {
        assert_eq!(
            fixture_u64(fixture, "automorphism_power"),
            u64::from(key.automorphism_power),
            "Galois automorphism power"
        );
        assert_eq!(
            fixture_u64(fixture, "entry_count"),
            u64::try_from(key.entries.len()).expect_value(),
            "Galois entry count"
        );
        let entry_fixtures = fixture_array(fixture, "entries");
        assert_eq!(
            entry_fixtures.len(),
            key.entries.len(),
            "Galois entry fixture count"
        );
        for (index, (entry_fixture, entry)) in entry_fixtures.iter().zip(&key.entries).enumerate() {
            assert_eq!(
                fixture_u64(entry_fixture, "index"),
                u64::try_from(index).expect_value(),
                "Galois entry index"
            );
            assert_eq!(
                fixture_u64(entry_fixture, "coefficient_count"),
                u64::from(params.polynomial_degree),
                "Galois entry coefficient count"
            );
            assert_eq!(
                fixture_str(entry_fixture, "b_sha256"),
                coefficient_vector_sha256_hex(&entry.b),
                "Galois entry b SHA-256"
            );
            assert_eq!(
                fixture_str(entry_fixture, "a_sha256"),
                coefficient_vector_sha256_hex(&entry.a),
                "Galois entry a SHA-256"
            );
        }
    }

    let rotation_fixtures = fixture_array(operation_vectors, "rotation_keys");
    assert_eq!(
        rotation_fixtures.len(),
        evaluation_keys.rotation_keys.len(),
        "rotation key fixture count"
    );
    for (fixture, key) in rotation_fixtures.iter().zip(&evaluation_keys.rotation_keys) {
        assert_eq!(
            fixture_u64(fixture, "rotation_steps"),
            u64::from(key.rotation_steps),
            "rotation steps"
        );
        let encoded_refresh = norito::to_bytes(&key.zero_refresh).expect_value();
        assert_eq!(
            fixture_u64(fixture, "expected_zero_refresh_bytes"),
            u64::try_from(encoded_refresh.len()).expect_value(),
            "rotation zero-refresh byte length"
        );
        assert_eq!(
            fixture_str(fixture, "expected_zero_refresh_sha256"),
            sha256_hex(&encoded_refresh),
            "rotation zero-refresh SHA-256"
        );
        assert_ciphertext_component_fixture(
            fixture_get(fixture, "zero_refresh_components"),
            "rotation zero-refresh",
            params,
            &key.zero_refresh,
        );
    }

    let bootstrap_fixture = fixture_get(operation_vectors, "bootstrap_key");
    let bootstrap_key = evaluation_keys.bootstrap_key.as_ref().expect_value();
    assert_eq!(
        fixture_str(bootstrap_fixture, "key_id"),
        bootstrap_key.key_id,
        "bootstrap key id"
    );
    assert_eq!(
        fixture_u64(bootstrap_fixture, "max_refresh_rounds"),
        u64::from(bootstrap_key.max_refresh_rounds),
        "bootstrap key max refresh rounds"
    );
    let encoded_refresh = norito::to_bytes(&bootstrap_key.zero_refresh).expect_value();
    assert_eq!(
        fixture_u64(bootstrap_fixture, "expected_zero_refresh_bytes"),
        u64::try_from(encoded_refresh.len()).expect_value(),
        "bootstrap zero-refresh byte length"
    );
    assert_eq!(
        fixture_str(bootstrap_fixture, "expected_zero_refresh_sha256"),
        sha256_hex(&encoded_refresh),
        "bootstrap zero-refresh SHA-256"
    );
    assert_ciphertext_component_fixture(
        fixture_get(bootstrap_fixture, "zero_refresh_components"),
        "bootstrap zero-refresh",
        params,
        &bootstrap_key.zero_refresh,
    );
    let round_refresh_fixtures = fixture_array(bootstrap_fixture, "round_refreshes");
    assert_eq!(
        round_refresh_fixtures.len(),
        usize::from(bootstrap_key.max_refresh_rounds),
        "bootstrap round-refresh fixture count"
    );
    assert_eq!(
        round_refresh_fixtures.len(),
        bootstrap_key.round_refreshes.len(),
        "bootstrap round-refresh key count"
    );
    for (round_index, (fixture, refresh)) in round_refresh_fixtures
        .iter()
        .zip(&bootstrap_key.round_refreshes)
        .enumerate()
    {
        assert_eq!(
            fixture_u64(fixture, "round_index"),
            u64::try_from(round_index).expect_value(),
            "bootstrap round-refresh index"
        );
        let encoded_refresh = norito::to_bytes(refresh).expect_value();
        assert_eq!(
            fixture_u64(fixture, "expected_refresh_bytes"),
            u64::try_from(encoded_refresh.len()).expect_value(),
            "bootstrap round-refresh byte length"
        );
        assert_eq!(
            fixture_str(fixture, "expected_refresh_sha256"),
            sha256_hex(&encoded_refresh),
            "bootstrap round-refresh SHA-256"
        );
        assert_ciphertext_component_fixture(
            fixture_get(fixture, "components"),
            "bootstrap round-refresh",
            params,
            refresh,
        );
    }
}

fn operation_fixture_full_bootstrap_material(
    params: &BfvParameters,
) -> BfvFullBootstrapCircuitMaterialV1 {
    let mut material = sample_full_bootstrap_material(params);
    material.verifier_key_digest = Hash::new(b"soracloud-full-bootstrap-verifier-key-artifact");
    material.verifier_key_material_commitment =
        Hash::new(b"soracloud-full-bootstrap-verifier-key-material-commitment");
    material
}

fn assert_bfv_full_bootstrap_material_fixture(
    operation_vectors: &norito::json::Value,
    params: &BfvParameters,
    public_key: &BfvPublicKey,
    evaluation_keys: &BfvEvaluationKeyBundle,
) {
    let fixture = fixture_get(operation_vectors, "full_bootstrap_material");
    let material = operation_fixture_full_bootstrap_material(params);
    assert_eq!(
        fixture_str(fixture, "circuit_id"),
        material.circuit_id,
        "full-bootstrap material circuit id"
    );
    assert_eq!(
        fixture_u64(fixture, "max_bootstrap_depth"),
        u64::from(material.max_bootstrap_depth),
        "full-bootstrap material max bootstrap depth"
    );
    assert_eq!(
        fixture_str(fixture, "parameter_digest_hex"),
        material.parameter_digest.to_string(),
        "full-bootstrap material parameter digest"
    );
    assert_eq!(
        fixture_str(fixture, "rns_modulus_chain_digest_hex"),
        material.rns_modulus_chain_digest.to_string(),
        "full-bootstrap material RNS modulus-chain digest"
    );
    assert_eq!(
        fixture_str(fixture, "key_switch_decomposition_chain_digest_hex"),
        material.key_switch_decomposition_chain_digest.to_string(),
        "full-bootstrap material key-switch decomposition-chain digest"
    );
    assert_eq!(
        fixture_str(fixture, "coefficient_to_slot_key_digest_hex"),
        material.coefficient_to_slot_key_digest.to_string(),
        "full-bootstrap material coefficient-to-slot digest"
    );
    assert_eq!(
        fixture_str(fixture, "slot_to_coefficient_key_digest_hex"),
        material.slot_to_coefficient_key_digest.to_string(),
        "full-bootstrap material slot-to-coefficient digest"
    );
    assert_eq!(
        fixture_str(fixture, "blind_rotation_key_digest_hex"),
        material.blind_rotation_key_digest.to_string(),
        "full-bootstrap material blind-rotation digest"
    );
    assert_eq!(
        fixture_str(fixture, "sample_extraction_key_digest_hex"),
        material.sample_extraction_key_digest.to_string(),
        "full-bootstrap material sample-extraction digest"
    );
    assert_eq!(
        fixture_str(fixture, "accumulator_digest_hex"),
        material.accumulator_digest.to_string(),
        "full-bootstrap material accumulator digest"
    );
    assert_eq!(
        fixture_str(fixture, "proof_public_input_schema_digest_hex"),
        material.proof_public_input_schema_digest.to_string(),
        "full-bootstrap material proof schema digest"
    );
    assert_eq!(
        fixture_str(fixture, "prover_key_digest_hex"),
        material.prover_key_digest.to_string(),
        "full-bootstrap material prover-key digest"
    );
    assert_eq!(
        fixture_str(fixture, "prover_key_material_commitment_hex"),
        material.prover_key_material_commitment.to_string(),
        "full-bootstrap material prover-key material commitment"
    );
    assert_eq!(
        fixture_str(fixture, "verifier_key_digest_hex"),
        material.verifier_key_digest.to_string(),
        "full-bootstrap material verifier-key digest"
    );
    assert_eq!(
        fixture_str(fixture, "verifier_key_material_commitment_hex"),
        material.verifier_key_material_commitment.to_string(),
        "full-bootstrap material verifier-key material commitment"
    );
    assert_eq!(
        fixture_str(fixture, "vk_commitment_hex"),
        material.verifier_key_material_commitment.to_string(),
        "full-bootstrap material proof vk commitment"
    );
    let material_digest =
        bfv_full_bootstrap_circuit_material_digest(params, &material).expect_value();
    assert_eq!(
        fixture_str(fixture, "expected_material_digest_hex"),
        material_digest.to_string(),
        "full-bootstrap material digest"
    );
    validate_bfv_full_bootstrap_material_proof_profile_v1(
        params,
        &material,
        &material.proof_public_input_schema_digest,
        Some(&material.verifier_key_material_commitment),
    )
    .expect_value();

    let mut full_bundle = evaluation_keys.clone();
    install_full_bootstrap_material(&mut full_bundle, params, public_key, material);
    let statement_digest = full_bundle
        .full_bootstrap_material_proof_statement_digest(params, public_key)
        .expect_value()
        .expect_value();
    assert_eq!(
        fixture_str(fixture, "expected_statement_digest_hex"),
        statement_digest.to_string(),
        "full-bootstrap material proof statement digest"
    );
}

fn assert_bfv_galois_switch_vectors(
    operation_vectors: &norito::json::Value,
    params: &BfvParameters,
    public_parameters: &BfvIdentifierPublicParameters,
    secret_key: &iroha_crypto::fhe_bfv::BfvSecretKey,
    evaluation_keys: &BfvEvaluationKeyBundle,
) {
    let vectors = fixture_array(operation_vectors, "galois_switch_vectors");
    assert!(
        !vectors.is_empty(),
        "Galois switch vector fixture must not be empty"
    );
    for vector in vectors {
        let power = u32::try_from(fixture_u64(vector, "automorphism_power")).expect_value();
        let key = evaluation_keys
            .galois_keys
            .iter()
            .find(|key| key.automorphism_power == power)
            .unwrap_or_else(|| panic!("fixture Galois key for power {power} is missing"));
        let input_plaintext = fixture_u64_array(vector, "input_plaintext_slots");
        let input = encrypt_from_seed(
            params,
            &public_parameters.public_key,
            &input_plaintext,
            fixture_str(vector, "seed_utf8").as_bytes(),
        )
        .expect_value();
        let encoded_input = norito::to_bytes(&input).expect_value();
        assert_eq!(
            fixture_u64(vector, "expected_input_ciphertext_bytes"),
            u64::try_from(encoded_input.len()).expect_value(),
            "Galois input byte length"
        );
        assert_eq!(
            fixture_str(vector, "expected_input_ciphertext_sha256"),
            sha256_hex(&encoded_input),
            "Galois input SHA-256"
        );

        let transformed = apply_galois_automorphism_ciphertext(params, key, &input).expect_value();
        let encoded_output = norito::to_bytes(&transformed).expect_value();
        assert_eq!(
            fixture_u64(vector, "expected_output_ciphertext_bytes"),
            u64::try_from(encoded_output.len()).expect_value(),
            "Galois output byte length"
        );
        assert_eq!(
            fixture_str(vector, "expected_output_ciphertext_sha256"),
            sha256_hex(&encoded_output),
            "Galois output SHA-256"
        );
        assert_ciphertext_component_fixture(
            fixture_get(vector, "output_components"),
            "Galois output",
            params,
            &transformed,
        );

        let plaintext = decrypt(params, secret_key, &transformed).expect_value();
        assert_eq!(
            fixture_str(vector, "expected_plaintext_sha256"),
            coefficient_vector_sha256_hex(&plaintext),
            "Galois output plaintext SHA-256"
        );
    }
}

fn assert_bfv_packed_galois_switch_vectors(
    operation_vectors: &norito::json::Value,
    params: &BfvParameters,
    public_parameters: &BfvIdentifierPublicParameters,
    secret_key: &iroha_crypto::fhe_bfv::BfvSecretKey,
    evaluation_keys: &BfvEvaluationKeyBundle,
) {
    let vectors = fixture_array(operation_vectors, "packed_galois_switch_vectors");
    assert!(
        !vectors.is_empty(),
        "packed Galois switch vector fixture must not be empty"
    );
    for vector in vectors {
        let power = u32::try_from(fixture_u64(vector, "automorphism_power")).expect_value();
        let key = evaluation_keys
            .galois_keys
            .iter()
            .find(|key| key.automorphism_power == power)
            .unwrap_or_else(|| panic!("fixture Galois key for power {power} is missing"));
        let input_slots = fixture_u64_array(vector, "input_packed_slots");
        let packed_plaintext = encode_packed_plaintext_slots(params, &input_slots).expect_value();
        assert_eq!(
            fixture_str(vector, "expected_packed_plaintext_sha256"),
            coefficient_vector_sha256_hex(&packed_plaintext),
            "packed Galois plaintext coefficient SHA-256"
        );

        let expected_permutation = fixture_u64_array(vector, "expected_slot_permutation")
            .into_iter()
            .map(|slot| usize::try_from(slot).expect_value())
            .collect::<Vec<_>>();
        assert_eq!(
            expected_permutation,
            packed_galois_slot_permutation(params, power).expect_value(),
            "packed Galois slot permutation"
        );
        let expected_slots = expected_permutation
            .iter()
            .map(|&input_index| input_slots[input_index])
            .collect::<Vec<_>>();
        assert_eq!(
            fixture_u64_array(vector, "expected_packed_slots"),
            expected_slots,
            "packed Galois expected slots"
        );

        let input = encrypt_from_seed(
            params,
            &public_parameters.public_key,
            &packed_plaintext,
            fixture_str(vector, "seed_utf8").as_bytes(),
        )
        .expect_value();
        let encoded_input = norito::to_bytes(&input).expect_value();
        assert_eq!(
            fixture_u64(vector, "expected_input_ciphertext_bytes"),
            u64::try_from(encoded_input.len()).expect_value(),
            "packed Galois input byte length"
        );
        assert_eq!(
            fixture_str(vector, "expected_input_ciphertext_sha256"),
            sha256_hex(&encoded_input),
            "packed Galois input SHA-256"
        );

        let transformed = apply_galois_automorphism_ciphertext(params, key, &input).expect_value();
        let encoded_output = norito::to_bytes(&transformed).expect_value();
        assert_eq!(
            fixture_u64(vector, "expected_output_ciphertext_bytes"),
            u64::try_from(encoded_output.len()).expect_value(),
            "packed Galois output byte length"
        );
        assert_eq!(
            fixture_str(vector, "expected_output_ciphertext_sha256"),
            sha256_hex(&encoded_output),
            "packed Galois output SHA-256"
        );
        assert_ciphertext_component_fixture(
            fixture_get(vector, "output_components"),
            "packed Galois output",
            params,
            &transformed,
        );

        let plaintext = decrypt(params, secret_key, &transformed).expect_value();
        assert_eq!(
            fixture_str(vector, "expected_plaintext_coefficients_sha256"),
            coefficient_vector_sha256_hex(&plaintext),
            "packed Galois output plaintext coefficient SHA-256"
        );
        assert_eq!(
            decode_packed_plaintext_slots(params, &plaintext).expect_value(),
            expected_slots,
            "packed Galois output slots"
        );
    }
}

fn assert_bfv_bootstrap_refresh_vectors(
    operation_vectors: &norito::json::Value,
    params: &BfvParameters,
    public_parameters: &BfvIdentifierPublicParameters,
    secret_key: &iroha_crypto::fhe_bfv::BfvSecretKey,
    evaluation_keys: &BfvEvaluationKeyBundle,
) {
    let vectors = fixture_array(operation_vectors, "bootstrap_refresh_vectors");
    assert!(
        !vectors.is_empty(),
        "bootstrap refresh vector fixture must not be empty"
    );
    let bootstrap_key = evaluation_keys.bootstrap_key.as_ref().expect_value();
    let rns_chain = registered_bfv_rns_modulus_chain(params).expect_value();
    for vector in vectors {
        assert_eq!(
            fixture_str(vector, "key_id"),
            bootstrap_key.key_id,
            "bootstrap refresh vector key id"
        );
        let refresh_rounds = u16::try_from(fixture_u64(vector, "refresh_rounds")).expect_value();
        assert!(
            refresh_rounds > 0,
            "bootstrap refresh vector rounds must be non-zero"
        );
        assert!(
            refresh_rounds <= bootstrap_key.max_refresh_rounds,
            "bootstrap refresh vector rounds exceed key capacity"
        );
        let input_plaintext = fixture_u64_array(vector, "input_plaintext_slots");
        let input = encrypt_from_seed(
            params,
            &public_parameters.public_key,
            &input_plaintext,
            fixture_str(vector, "seed_utf8").as_bytes(),
        )
        .expect_value();
        let encoded_input = norito::to_bytes(&input).expect_value();
        assert_eq!(
            fixture_u64(vector, "expected_input_ciphertext_bytes"),
            u64::try_from(encoded_input.len()).expect_value(),
            "bootstrap input byte length"
        );
        assert_eq!(
            fixture_str(vector, "expected_input_ciphertext_sha256"),
            sha256_hex(&encoded_input),
            "bootstrap input SHA-256"
        );

        let refreshed = bootstrap_ciphertext_rns_exact_rounds(
            params,
            &rns_chain,
            bootstrap_key,
            &input,
            refresh_rounds,
        )
        .expect_value();
        let encoded_output = norito::to_bytes(&refreshed).expect_value();
        assert_eq!(
            fixture_u64(vector, "expected_output_ciphertext_bytes"),
            u64::try_from(encoded_output.len()).expect_value(),
            "bootstrap output byte length"
        );
        assert_eq!(
            fixture_str(vector, "expected_output_ciphertext_sha256"),
            sha256_hex(&encoded_output),
            "bootstrap output SHA-256"
        );
        assert_ciphertext_component_fixture(
            fixture_get(vector, "output_components"),
            "bootstrap output",
            params,
            &refreshed,
        );

        let plaintext = decrypt(params, secret_key, &refreshed).expect_value();
        assert_eq!(
            fixture_str(vector, "expected_plaintext_sha256"),
            coefficient_vector_sha256_hex(&plaintext),
            "bootstrap output plaintext SHA-256"
        );
    }
}

fn bfv_operation_material(
    operation_vectors: &norito::json::Value,
) -> (
    BfvParameters,
    BfvIdentifierPublicParameters,
    iroha_crypto::fhe_bfv::BfvSecretKey,
    BfvEvaluationKeyBundle,
) {
    let params = ram_lfe_bfv_parameters_v1();
    let max_input_bytes =
        u16::try_from(fixture_u64(operation_vectors, "max_input_bytes")).expect_value();
    let (secret_key, public_key, relinearization_key) = keygen_from_seed(
        &params,
        fixture_str(operation_vectors, "keygen_seed_utf8").as_bytes(),
    )
    .expect_value();
    let public_parameters = BfvIdentifierPublicParameters {
        parameters: params,
        public_key: public_key.clone(),
        max_input_bytes,
    };
    public_parameters.validate().expect_value();
    assert_bfv_public_parameters_fixture(operation_vectors, &params, &public_parameters);
    assert_bfv_rns_modulus_chain_fixture(operation_vectors, &params);

    let rotation_keys = fixture_array(operation_vectors, "rotation_keys")
        .iter()
        .map(|key| {
            let steps = u32::try_from(fixture_u64(key, "rotation_steps")).expect_value();
            rotation_key_from_seed(
                &params,
                &public_key,
                steps,
                fixture_str(key, "seed_utf8").as_bytes(),
            )
            .expect_value()
        })
        .collect();
    let galois_keys = fixture_array(operation_vectors, "galois_keys")
        .iter()
        .map(|key| {
            let power = u32::try_from(fixture_u64(key, "automorphism_power")).expect_value();
            galois_key_from_seed(
                &params,
                &secret_key,
                power,
                fixture_str(key, "seed_utf8").as_bytes(),
            )
            .expect_value()
        })
        .collect();
    let bootstrap = fixture_get(operation_vectors, "bootstrap_key");
    let bootstrap_key = Some(
        bootstrap_key_with_max_refresh_rounds_from_seed(
            &params,
            &public_key,
            fixture_str(bootstrap, "key_id"),
            u16::try_from(fixture_u64(bootstrap, "max_refresh_rounds")).expect_value(),
            fixture_str(bootstrap, "seed_utf8").as_bytes(),
        )
        .expect_value(),
    );
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys,
        galois_keys,
        bootstrap_key,
    };
    evaluation_keys.validate(&params).expect_value();
    assert_bfv_evaluation_key_fixture(operation_vectors, &params, &evaluation_keys);
    assert_bfv_full_bootstrap_material_fixture(
        operation_vectors,
        &params,
        &public_key,
        &evaluation_keys,
    );
    assert_bfv_galois_switch_vectors(
        operation_vectors,
        &params,
        &public_parameters,
        &secret_key,
        &evaluation_keys,
    );
    assert_bfv_packed_galois_switch_vectors(
        operation_vectors,
        &params,
        &public_parameters,
        &secret_key,
        &evaluation_keys,
    );
    assert_bfv_bootstrap_refresh_vectors(
        operation_vectors,
        &params,
        &public_parameters,
        &secret_key,
        &evaluation_keys,
    );

    (params, public_parameters, secret_key, evaluation_keys)
}

fn operation_vector_inputs(
    public_parameters: &BfvIdentifierPublicParameters,
    vector: &norito::json::Value,
) -> Vec<BfvIdentifierCiphertext> {
    fixture_array(vector, "inputs")
        .iter()
        .map(|input| {
            if input.get("packed_slots").is_some() {
                let packed_slots = fixture_u64_array(input, "packed_slots");
                let packed_plaintext =
                    encode_packed_plaintext_slots(&public_parameters.parameters, &packed_slots)
                        .expect_value();
                assert_eq!(
                    fixture_str(input, "expected_packed_plaintext_sha256"),
                    coefficient_vector_sha256_hex(&packed_plaintext),
                    "{} input {} packed plaintext digest",
                    fixture_str(vector, "name"),
                    fixture_str(input, "seed_utf8")
                );
                let ciphertext = encrypt_from_seed(
                    &public_parameters.parameters,
                    &public_parameters.public_key,
                    &packed_plaintext,
                    fixture_str(input, "seed_utf8").as_bytes(),
                )
                .expect_value();
                let envelope = BfvIdentifierCiphertext {
                    slots: vec![ciphertext],
                };
                let encoded = norito::to_bytes(&envelope).expect_value();
                assert_eq!(
                    fixture_u64(input, "expected_ciphertext_bytes"),
                    u64::try_from(encoded.len()).expect_value(),
                    "{} input {} byte length",
                    fixture_str(vector, "name"),
                    fixture_str(input, "seed_utf8")
                );
                assert_eq!(
                    fixture_str(input, "expected_ciphertext_sha256"),
                    sha256_hex(&encoded),
                    "{} input {} digest",
                    fixture_str(vector, "name"),
                    fixture_str(input, "seed_utf8")
                );
                return envelope;
            }
            let input_bytes = hex::decode(fixture_str(input, "input_hex")).expect_value();
            let ciphertext = encrypt_identifier_from_seed(
                public_parameters,
                &input_bytes,
                fixture_str(input, "seed_utf8").as_bytes(),
            )
            .expect_value();
            let encoded = norito::to_bytes(&ciphertext).expect_value();
            assert_eq!(
                fixture_u64(input, "expected_ciphertext_bytes"),
                u64::try_from(encoded.len()).expect_value(),
                "{} input {} byte length",
                fixture_str(vector, "name"),
                fixture_str(input, "seed_utf8")
            );
            assert_eq!(
                fixture_str(input, "expected_ciphertext_sha256"),
                sha256_hex(&encoded),
                "{} input {} digest",
                fixture_str(vector, "name"),
                fixture_str(input, "seed_utf8")
            );
            ciphertext
        })
        .collect()
}

fn operation_vector_job(vector: &norito::json::Value) -> FheJobSpecV1 {
    let mut job = sample_fhe_job(Vec::new());
    match fixture_str(vector, "operation") {
        "Add" => {
            job.operation = FheJobOperationV1::Add;
        }
        "Multiply" => {
            job.operation = FheJobOperationV1::Multiply;
            job.requested_multiplication_depth =
                u16::try_from(fixture_u64(vector, "requested_multiplication_depth")).expect_value();
        }
        "RotateLeft" => {
            job.operation = FheJobOperationV1::RotateLeft;
            job.rotation_steps =
                u32::try_from(fixture_u64(vector, "rotation_steps")).expect_value();
        }
        "Bootstrap" => {
            job.operation = FheJobOperationV1::Bootstrap;
            job.bootstrap_count =
                u16::try_from(fixture_u64(vector, "bootstrap_count")).expect_value();
        }
        operation => panic!("unsupported fixture operation `{operation}`"),
    }
    job
}

fn output_plaintext_slots(
    params: &BfvParameters,
    secret_key: &iroha_crypto::fhe_bfv::BfvSecretKey,
    output: &BfvIdentifierCiphertext,
) -> Vec<u64> {
    output
        .slots
        .iter()
        .map(|slot| decrypt(params, secret_key, slot).expect_value()[0])
        .collect()
}

fn expected_plaintext_slots(vector: &norito::json::Value) -> Vec<u64> {
    fixture_array(vector, "expected_plaintext_slots")
        .iter()
        .map(|slot| slot.as_u64().expect_value())
        .collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode_upper(Sha256::digest(bytes))
}

fn coefficient_vector_sha256_hex(values: &[u64]) -> String {
    let encoded = norito::to_bytes(&values.to_vec()).expect_value();
    sha256_hex(&encoded)
}

fn coefficient_u128_vector_sha256_hex(values: &[u128]) -> String {
    let mut encoded = Vec::with_capacity(values.len() * 16);
    for value in values {
        encoded.extend_from_slice(&value.to_le_bytes());
    }
    sha256_hex(&encoded)
}

fn u64_coefficients_to_u128(values: &[u64]) -> Vec<u128> {
    values.iter().copied().map(u128::from).collect()
}

fn assert_ciphertext_component_fixture(
    fixture: &norito::json::Value,
    label: &str,
    params: &BfvParameters,
    ciphertext: &BfvCiphertext,
) {
    assert_eq!(
        fixture_u64(fixture, "coefficient_count"),
        u64::from(params.polynomial_degree),
        "{label} coefficient count"
    );
    assert_eq!(
        fixture_str(fixture, "c0_sha256"),
        coefficient_vector_sha256_hex(&ciphertext.c0),
        "{label} c0 SHA-256"
    );
    assert_eq!(
        fixture_str(fixture, "c1_sha256"),
        coefficient_vector_sha256_hex(&ciphertext.c1),
        "{label} c1 SHA-256"
    );
}

fn rns_sample_lhs_coefficients(params: &BfvParameters) -> Vec<u64> {
    rns_sample_coefficients(params, 3, params.plaintext_modulus + 11)
}

fn rns_sample_rhs_coefficients(params: &BfvParameters) -> Vec<u64> {
    rns_sample_coefficients(params, 5, params.plaintext_modulus + 29)
}

fn rns_sample_coefficients(params: &BfvParameters, index_offset: u64, multiplier: u64) -> Vec<u64> {
    (0..u64::from(params.polynomial_degree))
        .map(|index| {
            let coefficient = (u128::from(index + index_offset) * u128::from(multiplier))
                % u128::from(params.ciphertext_modulus);
            u64::try_from(coefficient).expect_value()
        })
        .collect()
}

fn execute_operation_vector(
    params: &BfvParameters,
    public_parameters: &BfvIdentifierPublicParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
    vector: &norito::json::Value,
) -> BfvIdentifierCiphertext {
    let inputs = operation_vector_inputs(public_parameters, vector);
    let job = operation_vector_job(vector);
    execute_soracloud_fhe_job(params, evaluation_keys, &job, &inputs).expect_value()
}

#[test]
fn soracloud_bfv_operation_vectors_match_shared_fixture() {
    let root = shared_bfv_fixture();
    assert_bfv_policy_identity_fixture(&root);
    let operation_vectors = fixture_operation_vectors(&root);
    let (params, public_parameters, secret_key, evaluation_keys) =
        bfv_operation_material(operation_vectors);
    let mut seen_digests = BTreeSet::new();
    let galois_key_powers = evaluation_keys
        .galois_keys
        .iter()
        .map(|key| key.automorphism_power)
        .collect::<BTreeSet<_>>();

    for vector in fixture_array(operation_vectors, "vectors") {
        let expected_depth = if fixture_str(vector, "operation") == "Multiply" {
            bfv_balanced_multiplication_depth(fixture_array(vector, "inputs").len()).expect_value()
        } else {
            0
        };
        assert_eq!(
            fixture_u64(vector, "requested_multiplication_depth"),
            u64::from(expected_depth),
            "{} requested multiplication depth",
            fixture_str(vector, "name")
        );
        if vector.get("automorphism_powers").is_some() {
            let rotation_steps =
                u32::try_from(fixture_u64(vector, "rotation_steps")).expect_value();
            let automorphism_powers = fixture_u64_array(vector, "automorphism_powers")
                .into_iter()
                .map(|power| u32::try_from(power).expect_value())
                .collect::<Vec<_>>();
            assert!(
                automorphism_powers.len() > 1,
                "{} Galois schedule must use multiple powers",
                fixture_str(vector, "name")
            );
            assert_eq!(
                automorphism_powers,
                packed_left_rotation_galois_automorphism_powers(&params, rotation_steps)
                    .expect_value(),
                "{} Galois schedule",
                fixture_str(vector, "name")
            );
            for power in &automorphism_powers {
                assert!(
                    galois_key_powers.contains(power),
                    "{} Galois schedule power {power} is missing from evaluation keys",
                    fixture_str(vector, "name")
                );
            }
        }
        let output =
            execute_operation_vector(&params, &public_parameters, &evaluation_keys, vector);
        let encoded_output = norito::to_bytes(&output).expect_value();
        assert_eq!(
            fixture_u64(vector, "expected_output_ciphertext_bytes"),
            u64::try_from(encoded_output.len()).expect_value(),
            "{} output byte length",
            fixture_str(vector, "name")
        );
        let digest = sha256_hex(&encoded_output);
        assert_eq!(
            fixture_str(vector, "expected_output_ciphertext_sha256"),
            digest,
            "{} output digest",
            fixture_str(vector, "name")
        );
        assert!(
            seen_digests.insert(digest.clone()),
            "operation fixture output digests must be unique: {digest}"
        );
        if vector.get("expected_packed_slots").is_some() {
            assert_eq!(
                output.slots.len(),
                1,
                "{} packed output must contain one ciphertext",
                fixture_str(vector, "name")
            );
            let plaintext = decrypt(&params, &secret_key, &output.slots[0]).expect_value();
            assert_eq!(
                fixture_str(vector, "expected_plaintext_coefficients_sha256"),
                coefficient_vector_sha256_hex(&plaintext),
                "{} packed plaintext coefficient digest",
                fixture_str(vector, "name")
            );
            assert_eq!(
                fixture_u64_array(vector, "expected_packed_slots"),
                decode_packed_plaintext_slots(&params, &plaintext).expect_value(),
                "{} packed output slots",
                fixture_str(vector, "name")
            );
            assert_ciphertext_component_fixture(
                fixture_get(vector, "output_components"),
                fixture_str(vector, "name"),
                &params,
                &output.slots[0],
            );
        } else {
            assert_eq!(
                expected_plaintext_slots(vector),
                output_plaintext_slots(&params, &secret_key, &output),
                "{} plaintext slots",
                fixture_str(vector, "name")
            );
        }
        if let Some(expected_utf8) = vector
            .get("expected_output_utf8")
            .and_then(norito::json::Value::as_str)
        {
            let plaintext =
                decrypt_identifier(&public_parameters, &secret_key, &output).expect_value();
            assert_eq!(expected_utf8.as_bytes(), plaintext);
        }
    }
}

#[test]
fn soracloud_bfv_key_fixture_rejects_valid_wrong_key_material() {
    let root = shared_bfv_fixture();
    let operation_vectors = fixture_operation_vectors(&root);
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, relinearization_key) =
        keygen_from_seed(&params, b"soracloud-fhe-wrong-keygen").expect_value();
    let wrong_public_parameters = BfvIdentifierPublicParameters {
        parameters: params,
        public_key: public_key.clone(),
        max_input_bytes: u16::try_from(fixture_u64(operation_vectors, "max_input_bytes"))
            .expect_value(),
    };
    wrong_public_parameters.validate().expect_value();
    let wrong_rotation_key = rotation_key_from_seed(
        &params,
        &public_key,
        1,
        fixture_str(
            &fixture_array(operation_vectors, "rotation_keys")[0],
            "seed_utf8",
        )
        .as_bytes(),
    )
    .expect_value();
    let wrong_bootstrap_key = bootstrap_key_from_seed(
        &params,
        &public_key,
        fixture_str(fixture_get(operation_vectors, "bootstrap_key"), "key_id"),
        fixture_str(fixture_get(operation_vectors, "bootstrap_key"), "seed_utf8").as_bytes(),
    )
    .expect_value();
    let wrong_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: vec![wrong_rotation_key],
        galois_keys: Vec::new(),
        bootstrap_key: Some(wrong_bootstrap_key),
    };
    wrong_keys.validate(&params).expect_value();

    let public_key_fixture = fixture_get(operation_vectors, "public_key");
    let encoded_public_key = norito::to_bytes(&wrong_public_parameters.public_key).expect_value();
    assert_ne!(
        fixture_str(public_key_fixture, "expected_sha256"),
        sha256_hex(&encoded_public_key),
        "fixture must reject a structurally valid but different public key"
    );
    let public_parameters_fixture = fixture_get(operation_vectors, "public_parameters");
    let encoded_public_parameters = norito::to_bytes(&wrong_public_parameters).expect_value();
    assert_ne!(
        fixture_str(public_parameters_fixture, "expected_sha256"),
        sha256_hex(&encoded_public_parameters),
        "fixture must reject structurally valid public parameters with a different key"
    );

    let key_fixture = fixture_get(operation_vectors, "evaluation_key_bundle");
    let encoded_keys = norito::to_bytes(&wrong_keys).expect_value();
    assert_ne!(
        fixture_str(key_fixture, "expected_sha256"),
        sha256_hex(&encoded_keys),
        "fixture must reject a structurally valid but different evaluation-key bundle"
    );
    assert_ne!(
        fixture_str(key_fixture, "expected_digest_hex"),
        wrong_keys.digest(&params).expect_value().to_string(),
        "fixture must reject a different domain-separated evaluation-key digest"
    );
    let wrong_relinearization_entry = &wrong_keys.relinearization_key.entries[0];
    let relinearization_fixture = &fixture_array(key_fixture, "relinearization_entries")[0];
    assert_ne!(
        fixture_str(relinearization_fixture, "b_sha256"),
        coefficient_vector_sha256_hex(&wrong_relinearization_entry.b),
        "fixture must reject wrong relinearization b component material"
    );
    assert_ne!(
        fixture_str(relinearization_fixture, "a_sha256"),
        coefficient_vector_sha256_hex(&wrong_relinearization_entry.a),
        "fixture must reject wrong relinearization a component material"
    );

    let rotation_fixture = &fixture_array(operation_vectors, "rotation_keys")[0];
    let encoded_rotation_refresh =
        norito::to_bytes(&wrong_keys.rotation_keys[0].zero_refresh).expect_value();
    assert_ne!(
        fixture_str(rotation_fixture, "expected_zero_refresh_sha256"),
        sha256_hex(&encoded_rotation_refresh),
        "fixture must reject wrong rotation refresh material"
    );
    let rotation_components = fixture_get(rotation_fixture, "zero_refresh_components");
    assert_ne!(
        fixture_str(rotation_components, "c0_sha256"),
        coefficient_vector_sha256_hex(&wrong_keys.rotation_keys[0].zero_refresh.c0),
        "fixture must reject wrong rotation refresh c0 component material"
    );
    assert_ne!(
        fixture_str(rotation_components, "c1_sha256"),
        coefficient_vector_sha256_hex(&wrong_keys.rotation_keys[0].zero_refresh.c1),
        "fixture must reject wrong rotation refresh c1 component material"
    );
    let bootstrap_fixture = fixture_get(operation_vectors, "bootstrap_key");
    let encoded_bootstrap_refresh = norito::to_bytes(
        &wrong_keys
            .bootstrap_key
            .as_ref()
            .expect_value()
            .zero_refresh,
    )
    .expect_value();
    assert_ne!(
        fixture_str(bootstrap_fixture, "expected_zero_refresh_sha256"),
        sha256_hex(&encoded_bootstrap_refresh),
        "fixture must reject wrong bootstrap refresh material"
    );
    let wrong_bootstrap_refresh = &wrong_keys
        .bootstrap_key
        .as_ref()
        .expect_value()
        .zero_refresh;
    let bootstrap_components = fixture_get(bootstrap_fixture, "zero_refresh_components");
    assert_ne!(
        fixture_str(bootstrap_components, "c0_sha256"),
        coefficient_vector_sha256_hex(&wrong_bootstrap_refresh.c0),
        "fixture must reject wrong bootstrap refresh c0 component material"
    );
    assert_ne!(
        fixture_str(bootstrap_components, "c1_sha256"),
        coefficient_vector_sha256_hex(&wrong_bootstrap_refresh.c1),
        "fixture must reject wrong bootstrap refresh c1 component material"
    );
}

#[test]
fn soracloud_fhe_policy_rejects_wrong_evaluation_key_digest() {
    let params = ram_lfe_bfv_parameters_v1();
    let policy = sample_fhe_policy();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    verify_soracloud_fhe_evaluation_key_digest(&params, &policy, &evaluation_keys).expect_value();

    let mut wrong_but_well_formed_keys = evaluation_keys;
    wrong_but_well_formed_keys.relinearization_key.entries[0].a[0] ^= 0x01;
    wrong_but_well_formed_keys.validate(&params).expect_value();
    let err =
        verify_soracloud_fhe_evaluation_key_digest(&params, &policy, &wrong_but_well_formed_keys)
            .expect_error();
    assert_invalid_parameter_contains(err, "evaluation-key digest");

    let mut wrong_policy = policy;
    wrong_policy.evaluation_key_digest = Hash::new(b"wrong-soracloud-fhe-evaluation-keys");
    let err = verify_soracloud_fhe_evaluation_key_digest(
        &params,
        &wrong_policy,
        &sample_bfv_evaluation_key_bundle(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "evaluation-key digest");
}

#[test]
fn soracloud_fhe_policy_rejects_wrong_refresh_transcript_digest() {
    let params = ram_lfe_bfv_parameters_v1();
    let policy = sample_fhe_policy();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let transcript = sample_bfv_refresh_transcript();
    verify_soracloud_fhe_refresh_transcript_digest(&params, &policy, &evaluation_keys, &transcript)
        .expect_value();

    let mut missing_bootstrap_statement = policy.clone();
    missing_bootstrap_statement.bootstrap_key_zero_refresh_proof_statement_digest = None;
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &missing_bootstrap_statement,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "bootstrap-capable policy");

    let mut stale_bootstrap_statement = policy.clone();
    stale_bootstrap_statement.max_bootstrap_count = 0;
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &stale_bootstrap_statement,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires bootstrap-capable policy");

    let mut wrong_bootstrap_statement = policy.clone();
    wrong_bootstrap_statement.bootstrap_key_zero_refresh_proof_statement_digest =
        Some(Hash::new(b"wrong-exact-bootstrap-proof-statement"));
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &wrong_bootstrap_statement,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "bootstrap-key proof statement digest");

    let mut non_bootstrap_policy = policy.clone();
    non_bootstrap_policy.max_bootstrap_count = 0;
    non_bootstrap_policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &non_bootstrap_policy,
        &evaluation_keys,
        &transcript,
    )
    .expect_value();

    let mut wrong_transcript = transcript.clone();
    wrong_transcript.rotation_transcripts[0]
        .seed
        .extend_from_slice(b"-wrong");
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &policy,
        &evaluation_keys,
        &wrong_transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "refresh transcript");

    let mut oversized_seed_transcript = transcript.clone();
    oversized_seed_transcript.rotation_transcripts[0].seed =
        vec![0xA5; BFV_REFRESH_TRANSCRIPT_SEED_MAX_BYTES + 1];
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &policy,
        &evaluation_keys,
        &oversized_seed_transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "rotation_transcripts.seed");

    let mut all_zero_seed_transcript = transcript.clone();
    all_zero_seed_transcript.rotation_transcripts[0].seed =
        vec![0; BFV_REFRESH_TRANSCRIPT_SEED_MAX_BYTES];
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &policy,
        &evaluation_keys,
        &all_zero_seed_transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "rotation_transcripts.seed");

    let mut duplicate_rotation_transcript = transcript.clone();
    duplicate_rotation_transcript
        .rotation_transcripts
        .push(BfvRotationRefreshTranscriptV1 {
            rotation_steps: duplicate_rotation_transcript.rotation_transcripts[0].rotation_steps,
            seed: b"soracloud-fhe-duplicate-rotation".to_vec(),
        });
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &policy,
        &evaluation_keys,
        &duplicate_rotation_transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "rotation_transcripts.rotation_steps");

    let mut oversized_key_id_transcript = transcript.clone();
    oversized_key_id_transcript
        .bootstrap_transcript
        .as_mut()
        .expect_value()
        .key_id = "k".repeat(BFV_REFRESH_TRANSCRIPT_BOOTSTRAP_KEY_ID_MAX_BYTES + 1);
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &policy,
        &evaluation_keys,
        &oversized_key_id_transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "bootstrap_transcript.key_id");

    let mut oversized_rounds_transcript = transcript.clone();
    oversized_rounds_transcript
        .bootstrap_transcript
        .as_mut()
        .expect_value()
        .max_refresh_rounds = u16::MAX;
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &policy,
        &evaluation_keys,
        &oversized_rounds_transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "bootstrap_transcript.max_refresh_rounds");

    let mut wrong_policy = policy;
    wrong_policy.evaluation_key_refresh_transcript_digest =
        Hash::new(b"wrong-soracloud-fhe-refresh-transcript");
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &wrong_policy,
        &evaluation_keys,
        &sample_bfv_refresh_transcript(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "refresh transcript digest");
}

#[test]
fn soracloud_fhe_policy_binds_public_key_proof_statement_digest() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let transcript = sample_bfv_refresh_transcript();
    let mut policy = sample_fhe_policy();
    policy.public_key_proof_statement_digest = Some(sample_bfv_public_key_proof_statement_digest());

    verify_soracloud_fhe_refresh_transcript_digest(&params, &policy, &evaluation_keys, &transcript)
        .expect_value();

    let mut missing_policy = policy.clone();
    missing_policy.public_key_proof_statement_digest = None;
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &missing_policy,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "public-key proof statement digest");

    let mut wrong_policy = policy;
    wrong_policy.public_key_proof_statement_digest =
        Some(Hash::new(b"wrong-soracloud-fhe-public-key-proof-statement"));
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &wrong_policy,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "public-key proof statement digest");
}

#[test]
fn soracloud_fhe_public_key_proof_rejects_missing_and_mismatched_policy_bound_proof()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let mut policy = sample_fhe_policy();
    let statement_hash = sample_bfv_public_key_proof_statement_digest();
    policy.public_key_proof_statement_digest = Some(statement_hash);

    let err = verify_soracloud_fhe_public_key_proof(
        &mut stx,
        &policy,
        policy.public_key_proof_statement_digest,
        None,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires public-key proof");

    let wrong_statement_proof =
        sample_fhe_public_key_proof(Hash::new(b"wrong-public-key-proof"), [0x51; 32]);
    let err = verify_soracloud_fhe_public_key_proof(
        &mut stx,
        &policy,
        policy.public_key_proof_statement_digest,
        Some(&wrong_statement_proof),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "public-key proof statement hash mismatch");
    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
fn soracloud_fhe_public_key_proof_accepts_verified_active_record() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_public_key_stark_vk_box();
    let (_vk_id, vk_commitment) = install_fhe_public_key_verifier_record(&mut stx, vk_box.clone());
    assert_eq!(vk_commitment, crate::zk::hash_vk(&vk_box));
    let mut policy = sample_fhe_policy();
    let statement_hash = sample_bfv_public_key_proof_statement_digest();
    policy.public_key_proof_statement_digest = Some(statement_hash);
    let proof = sample_verified_fhe_public_key_proof(statement_hash, &vk_box);
    stx.apply();
    let mut stx = state_block.transaction();

    verify_soracloud_fhe_public_key_proof(
        &mut stx,
        &policy,
        policy.public_key_proof_statement_digest,
        Some(&proof),
    )
    .expect_value();
    Ok(())
}

#[test]
fn soracloud_fhe_policy_binds_full_bootstrap_material_statement() {
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, relinearization_key) =
        keygen_from_seed(&params, b"soracloud-fhe-full-bootstrap-policy-keygen").expect_value();
    let bootstrap_key = full_bootstrap_key_from_material_v1(
        &params,
        &public_key,
        "soracloud-full-bootstrap-policy-key",
        sample_full_bootstrap_material(&params),
    )
    .expect_value();
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: Vec::new(),
        galois_keys: Vec::new(),
        bootstrap_key: Some(bootstrap_key),
    };
    let transcript = BfvEvaluationKeyRefreshTranscriptV1 {
        public_key,
        rotation_transcripts: Vec::new(),
        bootstrap_transcript: None,
    };
    let mut policy = sample_fhe_policy();
    policy.evaluation_key_digest = evaluation_keys.digest(&params).expect_value();
    policy.evaluation_key_refresh_transcript_digest = transcript
        .digest_for_evaluation_keys_with_mode(
            &params,
            &evaluation_keys,
            BfvRefreshTranscriptModeV1::ExactLift,
        )
        .expect_value();
    policy.public_key_proof_statement_digest = Some(public_key_proof_statement_digest_for(
        &params,
        &policy,
        &transcript,
    ));
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest = Some(
        transcript
            .full_bootstrap_material_proof_statement_digest_for_evaluation_keys(
                &params,
                &evaluation_keys,
            )
            .expect_value()
            .expect_value(),
    );
    verify_soracloud_fhe_refresh_transcript_digest(&params, &policy, &evaluation_keys, &transcript)
        .expect_value();

    let mut missing_statement = policy.clone();
    missing_statement.full_bootstrap_material_proof_statement_digest = None;
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &missing_statement,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "full-bootstrap policy must bind");

    let mut wrong_statement = policy.clone();
    wrong_statement.full_bootstrap_material_proof_statement_digest =
        Some(Hash::new(b"wrong-full-bootstrap-material-statement"));
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &wrong_statement,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "full-bootstrap material proof statement digest");

    let mut cross_mode_statement = policy.clone();
    cross_mode_statement.bootstrap_key_zero_refresh_proof_statement_digest =
        Some(sample_bfv_bootstrap_key_proof_statement_digest());
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &cross_mode_statement,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "must not bind bootstrap-key zero-refresh");

    let mut stale_statement = policy;
    stale_statement.max_bootstrap_count = 0;
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &stale_statement,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires bootstrap-capable policy");
}

#[test]
fn soracloud_fhe_full_bootstrap_material_profile_binds_proof_schema_and_verifier_commitment() {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    let statement_hash = Hash::new(b"soracloud-full-bootstrap-profile-statement");
    let vk_commitment = [0x62; Hash::LENGTH];
    let proof = sample_fhe_full_bootstrap_material_proof(statement_hash, vk_commitment);
    let transcript = sample_full_bootstrap_bfv_refresh_transcript();
    install_full_bootstrap_material(
        &mut evaluation_keys,
        &params,
        &transcript.public_key,
        sample_full_bootstrap_material(&params),
    );
    let mut material = sample_full_bootstrap_material(&params);
    material.verifier_key_material_commitment = Hash::prehashed(vk_commitment);
    let bootstrap_key = evaluation_keys.bootstrap_key.as_mut().expect_value();
    bootstrap_key.full_bootstrap_material = Some(material);

    verify_soracloud_fhe_full_bootstrap_material_proof_profile(
        &params,
        &evaluation_keys,
        Some(&proof),
    )
    .expect_value();

    let mut missing_vk_commitment_proof = proof.clone();
    missing_vk_commitment_proof.proof.vk_commitment = None;
    let err = verify_soracloud_fhe_full_bootstrap_material_proof_profile(
        &params,
        &evaluation_keys,
        Some(&missing_vk_commitment_proof),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires vk_commitment");

    let mut wrong_schema_keys = evaluation_keys.clone();
    wrong_schema_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material
        .as_mut()
        .expect_value()
        .proof_public_input_schema_digest =
        Hash::new(b"wrong-soracloud-full-bootstrap-proof-schema");
    let err = verify_soracloud_fhe_full_bootstrap_material_proof_profile(
        &params,
        &wrong_schema_keys,
        Some(&proof),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "proof public-input schema artifact digest");

    let mut wrong_verifier_keys = evaluation_keys;
    wrong_verifier_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material
        .as_mut()
        .expect_value()
        .verifier_key_material_commitment =
        Hash::new(b"wrong-soracloud-full-bootstrap-verifier-key-material-commitment");
    let err = verify_soracloud_fhe_full_bootstrap_material_proof_profile(
        &params,
        &wrong_verifier_keys,
        Some(&proof),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "verifier-key material commitment");
}

#[test]
fn soracloud_fhe_policy_binds_refresh_transcript_mode() {
    let (params, evaluation_keys, transcript, bounded_digest) =
        sample_bounded_noise_bfv_refresh_material();
    let mut bounded_policy = sample_fhe_policy();
    bounded_policy.evaluation_key_digest = evaluation_keys.digest(&params).expect_value();
    bounded_policy.evaluation_key_refresh_transcript_digest = bounded_digest;
    bounded_policy.refresh_transcript_mode = BfvRefreshTranscriptModeV1::BoundedNoise;
    bounded_policy.public_key_proof_statement_digest = Some(public_key_proof_statement_digest_for(
        &params,
        &bounded_policy,
        &transcript,
    ));
    bounded_policy.bootstrap_key_zero_refresh_proof_statement_digest = Some(
        transcript
            .bootstrap_key_zero_refresh_proof_statement_digest_for_evaluation_keys_with_mode(
                &params,
                &evaluation_keys,
                BfvRefreshTranscriptModeV1::BoundedNoise,
            )
            .expect_value()
            .expect_value(),
    );
    verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &bounded_policy,
        &evaluation_keys,
        &transcript,
    )
    .expect_value();
    assert_eq!(
        soracloud_fhe_ciphertext_bound_mode(&bounded_policy),
        BfvCiphertextBoundModeV1::BoundedNoise,
        "bounded policy must require bounded-noise ciphertext metadata"
    );

    let mut missing_bootstrap_statement = bounded_policy.clone();
    missing_bootstrap_statement.bootstrap_key_zero_refresh_proof_statement_digest = None;
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &missing_bootstrap_statement,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "bootstrap-capable policy");

    let mut wrong_bootstrap_statement = bounded_policy.clone();
    wrong_bootstrap_statement.bootstrap_key_zero_refresh_proof_statement_digest =
        Some(Hash::new(b"wrong-bootstrap-proof-statement"));
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &wrong_bootstrap_statement,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "bootstrap-key proof statement digest");

    let mut exact_mode_policy = bounded_policy.clone();
    exact_mode_policy.refresh_transcript_mode = BfvRefreshTranscriptModeV1::ExactLift;
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &params,
        &exact_mode_policy,
        &evaluation_keys,
        &transcript,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "refresh transcript");

    let mut bounded_mode_exact_policy = sample_fhe_policy();
    bounded_mode_exact_policy.refresh_transcript_mode = BfvRefreshTranscriptModeV1::BoundedNoise;
    let err = verify_soracloud_fhe_refresh_transcript_digest(
        &ram_lfe_bfv_parameters_v1(),
        &bounded_mode_exact_policy,
        &sample_bfv_evaluation_key_bundle(),
        &sample_bfv_refresh_transcript(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "refresh transcript");
}

#[test]
fn soracloud_fhe_bootstrap_key_proof_is_required_for_bootstrap_jobs() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let policy = sample_fhe_policy();
    let statement_hash = policy
        .bootstrap_key_zero_refresh_proof_statement_digest
        .expect_value();

    let err = verify_soracloud_fhe_bootstrap_key_proof(
        &mut stx,
        &policy,
        Some(statement_hash),
        None,
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires bootstrap-key proof");
    Ok(())
}

#[test]
fn soracloud_fhe_bootstrap_key_proof_requires_policy_statement_digest_for_bootstrap_jobs()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;

    let err = verify_soracloud_fhe_bootstrap_key_proof(
        &mut stx,
        &policy,
        policy.bootstrap_key_zero_refresh_proof_statement_digest,
        None,
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "proof statement digest");
    Ok(())
}

#[test]
fn soracloud_fhe_bootstrap_key_proof_rejects_non_bootstrap_jobs_before_decoding()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let policy = sample_fhe_policy();
    let statement_hash = policy
        .bootstrap_key_zero_refresh_proof_statement_digest
        .expect_value();
    let mut proof = sample_fhe_bootstrap_key_proof(statement_hash, [0x42; Hash::LENGTH]);
    proof.proof.proof.bytes = vec![0xA5];
    proof.proof.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
        &proof.proof.proof.bytes,
    )));

    let err = verify_soracloud_fhe_bootstrap_key_proof(
        &mut stx,
        &policy,
        Some(statement_hash),
        Some(&proof),
        false,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "only accepted for bootstrap operations");
    Ok(())
}

#[test]
fn soracloud_fhe_bootstrap_key_proof_rejects_statement_hash_mismatch() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let policy = sample_fhe_policy();
    let expected_statement_hash = policy
        .bootstrap_key_zero_refresh_proof_statement_digest
        .expect_value();
    let proof = sample_fhe_bootstrap_key_proof(
        Hash::new(b"wrong-bootstrap-key-proof-statement"),
        [0x42; Hash::LENGTH],
    );

    let err = verify_soracloud_fhe_bootstrap_key_proof(
        &mut stx,
        &policy,
        Some(expected_statement_hash),
        Some(&proof),
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "statement hash mismatch");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_material_proof_is_required_for_full_bootstrap_jobs()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest =
        Some(Hash::new(b"full-bootstrap-material-statement"));
    let statement_hash = policy
        .full_bootstrap_material_proof_statement_digest
        .expect_value();

    let err = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(statement_hash),
        None,
        #[cfg(feature = "zk-stark")]
        None,
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires full-bootstrap material proof");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_material_proof_rejects_non_bootstrap_jobs_before_decoding()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest =
        Some(Hash::new(b"full-bootstrap-material-statement"));
    let statement_hash = policy
        .full_bootstrap_material_proof_statement_digest
        .expect_value();
    let mut proof = sample_fhe_full_bootstrap_material_proof(statement_hash, [0x62; Hash::LENGTH]);
    proof.proof.proof.bytes = vec![0xA5];
    proof.proof.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
        &proof.proof.proof.bytes,
    )));

    let err = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(statement_hash),
        Some(&proof),
        #[cfg(feature = "zk-stark")]
        None,
        false,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "only accepted for full-bootstrap operations");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_material_proof_rejects_statement_hash_mismatch()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest =
        Some(Hash::new(b"expected-full-bootstrap-material-statement"));
    let expected_statement_hash = policy
        .full_bootstrap_material_proof_statement_digest
        .expect_value();
    let proof = sample_fhe_full_bootstrap_material_proof(
        Hash::new(b"wrong-full-bootstrap-material-proof-statement"),
        [0x62; Hash::LENGTH],
    );

    let err = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(expected_statement_hash),
        Some(&proof),
        #[cfg(feature = "zk-stark")]
        None,
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "statement hash mismatch");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_material_proof_rejects_unverified_fake_proof()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest =
        Some(Hash::new(b"full-bootstrap-material-statement"));
    let statement_hash = policy
        .full_bootstrap_material_proof_statement_digest
        .expect_value();
    #[cfg(feature = "zk-stark")]
    let verifier_key = sample_fhe_full_bootstrap_material_stark_vk_box();
    #[cfg(not(feature = "zk-stark"))]
    let verifier_key = sample_fhe_full_bootstrap_material_vk_box();
    let (_vk_id, vk_commitment) =
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, verifier_key);
    let proof = sample_fhe_full_bootstrap_material_proof(statement_hash, vk_commitment);
    #[cfg(feature = "zk-stark")]
    enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);

    let err = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(statement_hash),
        Some(&proof),
        #[cfg(feature = "zk-stark")]
        None,
        true,
    )
    .expect_error();
    #[cfg(feature = "zk-stark")]
    assert_invalid_parameter_contains(err, "native material AIR envelope");
    #[cfg(not(feature = "zk-stark"))]
    assert_invalid_parameter_contains(err, "requires the zk-stark feature");
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_stark_proof_finalizer_binds_circuit_and_hashes() {
    let statement_hash = Hash::new(b"full-bootstrap-finalizer-statement");
    let material_vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let material_proof_box = crate::zk::prove_stark_fri_open_verify_envelope(
        FHE_INPUT_ADMISSION_BACKEND,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
        &material_vk_box,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
    )
    .expect_value();

    let attachment = finalize_soracloud_fhe_full_bootstrap_stark_proof_attachment_v1(
        material_proof_box,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
        &FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_ATTACHMENT_CONTEXT,
    )
    .expect_value();
    let envelope = full_bootstrap_material_proof_attachment_envelope(&attachment).expect_value();
    assert_eq!(
        attachment.envelope_hash,
        Some(<[u8; Hash::LENGTH]>::from(Hash::new(
            &attachment.proof.bytes
        )))
    );
    assert_eq!(attachment.vk_commitment, Some(envelope.vk_hash));
    assert_eq!(
        attachment.vk_ref.name,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1
    );

    let execution_vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution_proof_box = sample_full_bootstrap_execution_generic_binding_air_proof_box(
        statement_hash,
        &execution_vk_box,
    );
    let err = finalize_soracloud_fhe_full_bootstrap_stark_proof_attachment_v1(
        execution_proof_box,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
        &FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_ATTACHMENT_CONTEXT,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "full-bootstrap proof circuit mismatch");
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_material_prover_emits_native_air_after_policy_inputs() {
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
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();

    let proof = prove_soracloud_fhe_full_bootstrap_material_proof_for_evaluation_keys_v1(
        &params,
        &evaluation_keys,
        &artifacts,
        &transcript,
        &vk_box,
    )
    .expect_value();
    let expected_statement_hash = transcript
        .full_bootstrap_material_proof_statement_digest_for_evaluation_keys(
            &params,
            &evaluation_keys,
        )
        .expect_value()
        .expect_value();
    assert_eq!(proof.statement_hash, expected_statement_hash);
    assert_eq!(proof.proof.vk_commitment, Some(crate::zk::hash_vk(&vk_box)));

    let (alternate_secret_key, _, _) =
        keygen_from_seed(&params, b"soracloud-fhe-material-caller-bound-artifacts").expect_value();
    let alternate_artifacts =
        sample_full_bootstrap_circuit_artifacts_for_secret(&params, &alternate_secret_key);
    let alternate_material =
        sample_full_bootstrap_material_for_artifacts(&params, &alternate_artifacts);
    let mut alternate_evaluation_keys = evaluation_keys.clone();
    alternate_evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material = Some(alternate_material);
    let alternate_input_material = bfv_full_bootstrap_material_proof_input_material_v1(
        &params,
        &transcript.public_key,
        &alternate_evaluation_keys,
        &alternate_artifacts,
    )
    .expect_value();
    let err =
        prove_soracloud_fhe_full_bootstrap_material_proof_from_input_material_for_evaluation_keys_v1(
            &params,
            &evaluation_keys,
            &artifacts,
            &transcript,
            &alternate_input_material,
            &vk_box,
        )
        .expect_error();
    assert_invalid_parameter_contains(
        err.clone(),
        "caller-bound input material digest failed validation",
    );
    assert_invalid_parameter_contains(err, "caller artifacts");
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_material_prover_rejects_role_spliced_artifacts() {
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
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();

    let mut role_spliced_artifacts = artifacts.clone();
    role_spliced_artifacts.sample_extraction_key =
        encode_bfv_full_bootstrap_circuit_artifact_payload_v1(
            &params,
            1,
            BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            b"role-spliced-soracloud-material-prover-sample-extraction",
        )
        .expect_value();
    evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material
        .as_mut()
        .expect_value()
        .sample_extraction_key_digest = Hash::new(&role_spliced_artifacts.sample_extraction_key);

    let err = prove_soracloud_fhe_full_bootstrap_material_proof_for_evaluation_keys_v1(
        &params,
        &evaluation_keys,
        &role_spliced_artifacts,
        &transcript,
        &vk_box,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "role");
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_material_prover_rejects_stale_proof_key_artifacts() {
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
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let full_bootstrap_material = evaluation_keys
        .bootstrap_key
        .as_ref()
        .and_then(|bootstrap_key| bootstrap_key.full_bootstrap_material.as_ref())
        .expect_value();
    let evaluator_artifact_set_digest = bfv_full_bootstrap_evaluator_artifact_set_digest_v1(
        &params,
        1,
        &artifacts.coefficient_to_slot_key,
        &artifacts.slot_to_coefficient_key,
        &artifacts.blind_rotation_key,
        &artifacts.sample_extraction_key,
        &artifacts.accumulator,
        &artifacts.proof_public_input_schema,
        &artifacts.arithmetic_air_constraint_system,
    )
    .expect_value();
    let stale_evaluator_artifact_set_digest = Hash::new(
        b"retargeted Core material prover full-bootstrap proof-key evaluator artifact set digest v1",
    );
    assert_ne!(
        stale_evaluator_artifact_set_digest, evaluator_artifact_set_digest,
        "stale proof-key artifacts must target a different evaluator artifact set"
    );
    let execution_vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let stale_prover_key_material =
        encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1(
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        )
        .expect_value();
    let stale_verifier_key_material =
        sample_full_bootstrap_native_verifier_material_for_core_vk(&execution_vk_box);
    let (stale_prover_key_artifact, stale_verifier_key_artifact) =
        sample_full_bootstrap_proof_key_artifact_payloads(
            &params,
            full_bootstrap_material.proof_public_input_schema_digest,
            stale_evaluator_artifact_set_digest,
            &stale_prover_key_material,
            &stale_verifier_key_material,
        );

    let mut stale_prover_artifacts = artifacts.clone();
    stale_prover_artifacts.prover_key = stale_prover_key_artifact;
    let err = prove_soracloud_fhe_full_bootstrap_material_proof_for_evaluation_keys_v1(
        &params,
        &evaluation_keys,
        &stale_prover_artifacts,
        &transcript,
        &vk_box,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "artifact");

    let mut stale_verifier_artifacts = artifacts.clone();
    stale_verifier_artifacts.verifier_key = stale_verifier_key_artifact;
    let err = prove_soracloud_fhe_full_bootstrap_material_proof_for_evaluation_keys_v1(
        &params,
        &evaluation_keys,
        &stale_verifier_artifacts,
        &transcript,
        &vk_box,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "artifact");
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_material_input_prover_rejects_role_spliced_artifacts() {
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
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let input_material = bfv_full_bootstrap_material_proof_input_material_v1(
        &params,
        &transcript.public_key,
        &evaluation_keys,
        &artifacts,
    )
    .expect_value();

    let mut role_spliced_input_material = input_material;
    role_spliced_input_material
        .artifact_bundle
        .sample_extraction_key = encode_bfv_full_bootstrap_circuit_artifact_payload_v1(
        &params,
        1,
        BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
        b"role-spliced-soracloud-material-input-prover-sample-extraction",
    )
    .expect_value();
    let role_spliced_sample_extraction_digest = Hash::new(
        &role_spliced_input_material
            .artifact_bundle
            .sample_extraction_key,
    );
    role_spliced_input_material
        .evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material
        .as_mut()
        .expect_value()
        .sample_extraction_key_digest = role_spliced_sample_extraction_digest;
    role_spliced_input_material.statement_hash = role_spliced_input_material
        .evaluation_keys
        .full_bootstrap_material_proof_statement_digest(&params, &transcript.public_key)
        .expect_value()
        .expect_value();

    let err =
        prove_soracloud_fhe_full_bootstrap_material_proof_from_input_material_for_evaluation_keys_v1(
            &params,
            &role_spliced_input_material.evaluation_keys,
            &role_spliced_input_material.artifact_bundle,
            &transcript,
            &role_spliced_input_material,
            &vk_box,
        )
        .expect_error();
    assert_invalid_parameter_contains(
        err.clone(),
        "caller-bound input material digest failed validation",
    );
    assert_invalid_parameter_contains(err, "role");
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_material_audited_prover_accepts_release_package() {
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
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let reviewer_key_pair = checked_keypair();
    let (release_audit_package, release_audit_package_digest) =
        sample_full_bootstrap_release_audit_package_and_digest(
            &params,
            &evaluation_keys,
            &artifacts,
            &reviewer_key_pair,
        );

    let proof =
        prove_soracloud_fhe_full_bootstrap_material_proof_for_evaluation_keys_with_release_audit_v1(
            &params,
            &evaluation_keys,
            &artifacts,
            &transcript,
            &vk_box,
            &release_audit_package,
            release_audit_package_digest,
            "sora-zk-audit-wg-2026",
            reviewer_key_pair.public_key(),
        )
        .expect_value();
    proof.validate().expect_value();
    let expected_statement_hash = transcript
        .full_bootstrap_material_proof_statement_digest_for_evaluation_keys(
            &params,
            &evaluation_keys,
        )
        .expect_value()
        .expect_value();
    assert_eq!(proof.statement_hash, expected_statement_hash);
    assert_eq!(proof.proof.vk_commitment, Some(crate::zk::hash_vk(&vk_box)));
}
