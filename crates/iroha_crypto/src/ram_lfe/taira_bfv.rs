//! Taira-only execution of the diagnostic exact BFV profiles on public test data.
//! The exact profile provides no confidentiality. Never reuse secrets or inputs.

use super::{
    BfvIdentifierCiphertext, BfvIdentifierPublicParameters, BfvSecretKey, ClientRequest,
    EvalResponse, HiddenRamFheProgram, PolicyCommitment, RAM_LFE_BFV_IDENTIFIER_SLOT_COUNT,
    RamLfeBackend, RamLfeError, derive_identifier_key_material_from_seed,
    evaluate_diagnostic_commitment_with_hidden_program, initialization, map_bfv_error,
    validate_request, validate_secret, weak_resolver_secret,
};
use iroha_primitives::chain_id::TAIRA_CHAIN_ID;

fn require_taira(chain_id: &str) -> Result<(), RamLfeError> {
    if chain_id != TAIRA_CHAIN_ID {
        return Err(RamLfeError::InsecureBfvProfile);
    }
    Ok(())
}

fn validate_material(seed: &[u8], associated_data: &[u8]) -> Result<(), RamLfeError> {
    validate_secret(seed)?;
    if weak_resolver_secret(seed) {
        return Err(RamLfeError::WeakResolverSecret);
    }
    initialization::validate_associated_data(associated_data)
}

/// Derive disposable Taira test keys for a RAM-LFE policy. Use the canonical
/// program ID bytes as associated data and an independent test-only seed.
///
/// # Errors
/// Rejects other chains, invalid seeds, oversized context and unregistered capacities.
pub fn taira_bfv_key_material(
    chain_id: &str,
    max_input_bytes: u16,
    seed: &[u8],
    associated_data: &[u8],
) -> Result<
    (
        BfvIdentifierPublicParameters,
        BfvSecretKey,
        crate::BfvRelinearizationKey,
    ),
    RamLfeError,
> {
    require_taira(chain_id)?;
    validate_material(seed, associated_data)?;
    derive_identifier_key_material_from_seed(
        &crate::ram_lfe_bfv_parameters_v1(),
        max_input_bytes,
        seed,
        associated_data,
    )
    .map_err(|error| map_bfv_error(&error))
}

/// Encode public test bytes for Taira's registered BFV execute route using fresh
/// OS randomness. The exact profile cannot protect private data.
///
/// # Errors
/// Rejects other chains, invalid parameters or input, entropy and encoding failures.
#[cfg(feature = "rand")]
pub fn encrypt_taira_bfv_input(
    chain_id: &str,
    public_parameters: &BfvIdentifierPublicParameters,
    input: &[u8],
) -> Result<Vec<u8>, RamLfeError> {
    require_taira(chain_id)?;
    if input.is_empty() {
        return Err(RamLfeError::EmptyInput);
    }
    let coins = super::RamLfeSecret::generate().map_err(|_| RamLfeError::DerivationFailed)?;
    let ciphertext =
        crate::fhe_bfv::encrypt_identifier_from_seed(public_parameters, input, coins.as_bytes())
            .map_err(|error| map_bfv_error(&error))?;
    super::OwnedCiphertexts::from_vec(ciphertext.slots).encode_output()
}

/// Evaluate a Taira BFV policy over a canonical, fixed-capacity ciphertext.
/// The caller supplies the ledger's chain identity and verifies policy authority.
/// Both backends return ciphertext. No private data may be used on this profile.
///
/// # Errors
/// Rejects other chains, non-BFV policies, malformed inputs and mismatched commitments.
pub fn evaluate_taira_bfv_with_hidden_program(
    chain_id: &str,
    secret: &[u8],
    commitment: &PolicyCommitment,
    request: &ClientRequest,
    program: Option<&HiddenRamFheProgram>,
) -> Result<EvalResponse, RamLfeError> {
    require_taira(chain_id)?;
    if !matches!(
        commitment.backend,
        RamLfeBackend::BfvAffineV1 | RamLfeBackend::BfvProgrammedV1
    ) {
        return Err(RamLfeError::UnsupportedBackend(
            commitment.backend.as_str().to_owned(),
        ));
    }
    validate_material(secret, &request.associated_data)?;
    validate_request(request)?;
    let ciphertext: BfvIdentifierCiphertext =
        norito::decode_canonical(&request.normalized_input)
            .map_err(|error| RamLfeError::TranscriptEncoding(error.to_string()))?;
    if ciphertext.slots.len() != RAM_LFE_BFV_IDENTIFIER_SLOT_COUNT {
        return Err(RamLfeError::Bfv(
            "expected a full BFV input envelope".into(),
        ));
    }
    let params = crate::ram_lfe_bfv_parameters_v1();
    for slot in &ciphertext.slots {
        crate::fhe_bfv::validate_ciphertext(&params, slot)
            .and_then(|()| crate::fhe_bfv::validate_ciphertext_not_all_zero("BFV input", slot))
            .map_err(|error| map_bfv_error(&error))?;
    }
    evaluate_diagnostic_commitment_with_hidden_program(secret, commitment, request, program)
}

#[cfg(all(test, feature = "rand"))]
mod tests {
    use super::*;
    use crate::{
        BfvEvaluationKeyBundle, HiddenRamFheInstruction, bfv_affine_policy_commitment,
        bfv_programmed_policy_commitment_with_program, decrypt,
        try_bfv_programmed_public_parameters_with_program,
    };

    #[test]
    fn taira_bfv_evaluates_only_canonical_test_ciphertexts_and_returns_ciphertexts() {
        let secret = [0x59; 32];
        let context = b"taira-test-program";
        let (public, opening, relinearization_key) =
            taira_bfv_key_material(TAIRA_CHAIN_ID, 63, &secret, context).unwrap();
        let input = encrypt_taira_bfv_input(TAIRA_CHAIN_ID, &public, b"test").unwrap();
        assert_ne!(
            input,
            encrypt_taira_bfv_input(TAIRA_CHAIN_ID, &public, b"test").unwrap()
        );
        let mut request = ClientRequest {
            normalized_input: input,
            associated_data: context.to_vec(),
        };
        let affine =
            bfv_affine_policy_commitment(&secret, &norito::encode_canonical(&public).unwrap())
                .unwrap();
        let keys = BfvEvaluationKeyBundle {
            relinearization_key,
            rotation_keys: vec![],
            galois_keys: vec![],
            bootstrap_key: None,
        };
        let mut builder = HiddenRamFheProgram::builder().unwrap();
        builder
            .push(HiddenRamFheInstruction::LoadInput(0, 1))
            .unwrap();
        builder.push(HiddenRamFheInstruction::Output(0)).unwrap();
        let program = builder.finish().unwrap();
        let bundle = try_bfv_programmed_public_parameters_with_program(
            public.clone(),
            keys,
            &program,
            crate::RamLfeVerificationMode::Signed,
            None,
        )
        .unwrap();
        let programmed = bfv_programmed_policy_commitment_with_program(
            &secret,
            &norito::encode_canonical(&bundle).unwrap(),
            &program,
        )
        .unwrap();
        for (policy, hidden) in [(&affine, None), (&programmed, Some(&program))] {
            let response = evaluate_taira_bfv_with_hidden_program(
                TAIRA_CHAIN_ID,
                &secret,
                policy,
                &request,
                hidden,
            )
            .unwrap();
            assert_eq!(
                crate::taira_bfv_output_hashes(policy, &response.output).unwrap(),
                (response.opaque_id, response.receipt_hash)
            );
            let output: BfvIdentifierCiphertext =
                norito::decode_canonical(&response.output).unwrap();
            assert_eq!(
                output.slots.len(),
                if hidden.is_some() {
                    1
                } else {
                    super::super::BFV_AFFINE_OUTPUT_BYTES
                }
            );
            if hidden.is_none() {
                let bytes =
                    super::super::decrypt_affine_outputs(&public, &opening, &output.slots).unwrap();
                assert_eq!(bytes.len(), super::super::BFV_AFFINE_OUTPUT_BYTES);
            }
            for slot in &output.slots {
                let opened = decrypt(&public.parameters, &opening, slot).unwrap();
                assert!(opened[1..].iter().all(|&v| v == 0));
                if hidden.is_some() {
                    assert_eq!(opened[0], u64::from(b't'));
                } else {
                    assert!(u8::try_from(opened[0]).is_ok());
                }
            }
            assert_eq!(
                evaluate_taira_bfv_with_hidden_program("taira", &secret, policy, &request, hidden),
                Err(RamLfeError::InsecureBfvProfile)
            );
            assert_eq!(
                crate::evaluate_commitment_with_hidden_program(&secret, policy, &request, hidden),
                Err(RamLfeError::InsecureBfvProfile)
            );
        }
        assert!(taira_bfv_key_material("369", 63, &secret, context).is_err());
        assert!(taira_bfv_key_material(TAIRA_CHAIN_ID, 63, &[0; 32], context).is_err());
        assert!(encrypt_taira_bfv_input("mainnet", &public, b"test").is_err());
        assert!(encrypt_taira_bfv_input(TAIRA_CHAIN_ID, &public, &[1; 64]).is_err());
        let mut envelope: BfvIdentifierCiphertext =
            norito::decode_canonical(&request.normalized_input).unwrap();
        envelope.slots[0].c0.fill(0);
        envelope.slots[0].c1.fill(0);
        request.normalized_input = norito::encode_canonical(&envelope).unwrap();
        assert!(matches!(
            evaluate_taira_bfv_with_hidden_program(
                TAIRA_CHAIN_ID,
                &secret,
                &affine,
                &request,
                None
            ),
            Err(RamLfeError::Bfv(_))
        ));
        envelope.slots.pop();
        request.normalized_input = norito::encode_canonical(&envelope).unwrap();
        assert!(matches!(
            evaluate_taira_bfv_with_hidden_program(
                TAIRA_CHAIN_ID,
                &secret,
                &programmed,
                &request,
                Some(&program)
            ),
            Err(RamLfeError::Bfv(_))
        ));
        request.normalized_input = vec![1, 2, 3];
        assert!(matches!(
            evaluate_taira_bfv_with_hidden_program(
                TAIRA_CHAIN_ID,
                &secret,
                &affine,
                &request,
                None
            ),
            Err(RamLfeError::TranscriptEncoding(_))
        ));
    }
}
