//! Production refusal is separate from retained exact-arithmetic diagnostics.

use super::*;

fn diagnostic_policy(backend: RamLfeBackend) -> PolicyCommitment {
    PolicyCommitment {
        backend,
        policy_hash: Hash::new(b"diagnostic-policy"),
        public_parameters: vec![0xff],
    }
}

#[test]
fn production_admission_rejects_both_exact_lift_backends() {
    for backend in [RamLfeBackend::BfvAffineV1, RamLfeBackend::BfvProgrammedV1] {
        assert_eq!(
            backend.require_production_support(),
            Err(RamLfeError::InsecureBfvProfile)
        );
    }
    RamLfeBackend::HkdfSha3_512PrfV1
        .require_production_support()
        .unwrap();
    assert!(
        RamLfeError::InsecureBfvProfile
            .to_string()
            .contains("noiseless public-key equation")
    );
}

#[test]
fn public_evaluators_reject_before_secret_request_or_program_validation() {
    let request = ClientRequest {
        normalized_input: Vec::new(),
        associated_data: Vec::new(),
    };
    for backend in [RamLfeBackend::BfvAffineV1, RamLfeBackend::BfvProgrammedV1] {
        let policy = diagnostic_policy(backend);
        assert_eq!(
            evaluate_commitment(&[], &policy, &request),
            Err(RamLfeError::InsecureBfvProfile)
        );
        assert_eq!(
            evaluate_taira_bfv_with_hidden_program("mainnet", &[], &policy, &request, None),
            Err(RamLfeError::InsecureBfvProfile)
        );
    }
}

#[test]
fn diagnostic_tracing_and_production_evaluation_require_distinct_backends() {
    let policy = diagnostic_policy(RamLfeBackend::BfvProgrammedV1);
    let request = ClientRequest {
        normalized_input: vec![0xff],
        associated_data: Vec::new(),
    };
    assert_eq!(
        evaluate_commitment(&[], &policy, &request),
        Err(RamLfeError::InsecureBfvProfile)
    );
    let secret = &[0x74; 32];
    let prf = policy_commitment(secret, Vec::new()).unwrap();
    assert!(matches!(
        evaluate_diagnostic_programmed_with_trace(
            secret,
            &prf,
            &request,
            &default_bfv_programmed_hidden_program(),
        ),
        Err(RamLfeError::UnsupportedBackend(_))
    ));
}

#[test]
fn explicit_prf_evaluation_still_uses_public_facade() {
    let secret = &[0x74; 32];
    let policy = policy_commitment(secret, b"prf-context".to_vec()).unwrap();
    let request = ClientRequest {
        normalized_input: b"public-request".to_vec(),
        associated_data: b"public-associated-data".to_vec(),
    };
    let first = evaluate_commitment(secret, &policy, &request).unwrap();
    let second = evaluate_hkdf_prf(secret, &policy, &request).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.backend, RamLfeBackend::HkdfSha3_512PrfV1);
}

#[test]
fn attestation_key_requires_an_intact_ml_dsa_87_envelope() {
    for (algorithm, size) in [
        (crate::Algorithm::Ed25519, 32),
        (crate::Algorithm::MlDsa, crate::ML_DSA_65_PUBLIC_KEY_BYTES),
        (
            crate::Algorithm::MlDsa87,
            crate::ML_DSA_87_PUBLIC_KEY_BYTES - 1,
        ),
    ] {
        let key = crate::PublicKey(crate::PublicKeyCompact::new(algorithm, &vec![1; size]));
        assert!(require_attestation_key(&key).is_err());
    }
    let zero = crate::PublicKey(crate::PublicKeyCompact::new(
        crate::Algorithm::MlDsa87,
        &[0; crate::ML_DSA_87_PUBLIC_KEY_BYTES],
    ));
    assert!(require_attestation_key(&zero).is_err());
    #[cfg(feature = "pqc")]
    {
        let pair =
            crate::KeyPair::try_from_seed(vec![0xa5; 32], crate::Algorithm::MlDsa87).unwrap();
        require_attestation_key(pair.public_key()).unwrap();
    }
}

#[test]
fn resolver_secret_bounds_hold_for_import_commitment_and_evaluation() {
    let policy = policy_commitment(&[0x43; 32], Vec::new()).unwrap();
    let request = ClientRequest {
        normalized_input: b"public-request".to_vec(),
        associated_data: Vec::new(),
    };
    for weak in [vec![1; 31], vec![0; 32], vec![0; RAM_LFE_SECRET_MAX_BYTES]] {
        assert!(matches!(
            RamLfeSecret::try_from(weak.clone()),
            Err(RamLfeSecretError::Weak)
        ));
        assert_eq!(
            policy_commitment(&weak, Vec::new()),
            Err(RamLfeError::WeakResolverSecret)
        );
        assert_eq!(
            evaluate_commitment(&weak, &policy, &request),
            Err(RamLfeError::WeakResolverSecret)
        );
        assert_eq!(
            derive_phone_retail_nullifier_v1(&weak, &[1; 32], "+15551234567"),
            Err(RamLfeError::WeakPhoneNullifierSecret)
        );
    }
    for len in [RAM_LFE_SECRET_MIN_BYTES, RAM_LFE_SECRET_MAX_BYTES] {
        let secret = RamLfeSecret::try_from(vec![0x43; len]).unwrap();
        let policy = policy_commitment(&secret, Vec::new()).unwrap();
        evaluate_commitment(&secret, &policy, &request).unwrap();
    }
}

#[cfg(feature = "rand")]
#[test]
fn resolver_key_generation_draws_fresh_full_width_keys() {
    let first = RamLfeSecret::generate().unwrap();
    let second = RamLfeSecret::generate().unwrap();
    assert_eq!(first.len(), 32);
    assert_ne!(first, second);
    assert!(!weak_resolver_secret(&first));
}
