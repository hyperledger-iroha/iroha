//! Owner-signed evaluation of registered BFV programs on the configured Taira genesis.

use super::*;
use iroha_crypto::{
    BfvIdentifierCiphertext, RamLfeBackend, decode_bfv_programmed_public_parameters,
    encrypt_taira_bfv_input, ram_lfe_output_hash, taira_bfv_output_hashes,
};
use iroha_data_model::ram_lfe::{
    RamLfeExecutionReceipt, RamLfeProgramPolicy, taira_bfv_execution_metadata,
};
use iroha_torii_shared::{
    TAIRA_CHAIN_DISCRIMINANT,
    ram_lfe::{RamLfeExecuteResponseDto, TAIRA_BFV_MAX_BODY_BYTES, TairaBfvRequest},
    route_catalog::application_api::RAM_LFE_PROGRAMS_BY_PROGRAM_ID_EXECUTE_POST,
};

// The evaluator bounds a canonical output at 1 MiB. Allow its hex encoding,
// the ML-DSA-87 receipt and the duplicated program and output commitments.
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024 + 64 * 1024;

/// A Taira test result authenticated by the resolver in the supplied program policy.
/// The signature attests to the result and provides no proof of correct execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TairaBfvExecution {
    /// Canonical Norito `BfvIdentifierCiphertext` frame covered by the receipt.
    pub output_ciphertext: Vec<u8>,
    /// Original signed statement checked against the program, genesis, input and output.
    pub receipt: RamLfeExecutionReceipt,
}

impl Client {
    /// Encrypt public test bytes and execute an active Taira BFV program as its owner.
    ///
    /// Supply a policy authenticated independently against the configured ledger.
    /// The diagnostic BFV profile provides no confidentiality. Use disposable test data.
    /// This method sends one account-signed request and verifies the response locally.
    ///
    /// # Errors
    /// Rejects other networks, inactive or mismatched policies, malformed inputs,
    /// transport errors and receipts with invalid signatures, commitments or leases.
    pub fn execute_taira_bfv_program(
        &self,
        policy: &RamLfeProgramPolicy,
        input: &[u8],
    ) -> Result<TairaBfvExecution> {
        if !iroha_data_model::is_taira_testnet(&self.chain)
            || self.account_chain_discriminant != TAIRA_CHAIN_DISCRIMINANT
            || !policy.active
            || policy.owner != self.account
        {
            return Err(eyre!("expected the active Taira program owner's client"));
        }
        let metadata = taira_bfv_execution_metadata(policy, &self.chain, &self.network_id)
            .map_err(|error| eyre!(error))?;
        let public = &policy.commitment.public_parameters;
        let encryption = match policy.backend {
            RamLfeBackend::BfvAffineV1 => norito::decode_canonical(public)?,
            RamLfeBackend::BfvProgrammedV1 => {
                decode_bfv_programmed_public_parameters(public)?.encryption
            }
            RamLfeBackend::HkdfSha3_512PrfV1 => return Err(eyre!("expected a BFV program")),
        };
        let ciphertext = encrypt_taira_bfv_input(self.chain.as_str(), &encryption, input)?;
        let body = norito::json::to_vec(&TairaBfvRequest {
            input_ciphertext_hex: hex::encode_upper(&ciphertext),
        })?;
        if body.len() > TAIRA_BFV_MAX_BODY_BYTES {
            return Err(eyre!("Taira BFV input exceeds the execution body limit"));
        }
        let program = policy.program_id.to_string();
        if matches!(program.as_str(), "." | "..") {
            return Err(eyre!("invalid BFV program path segment"));
        }
        let (base, action) = RAM_LFE_PROGRAMS_BY_PROGRAM_ID_EXECUTE_POST
            .path()
            .split_once("/{program_id}/")
            .ok_or_else(|| eyre!("invalid RAM-LFE execution route"))?;
        let url = join_torii_url_with_path_segments(&self.torii_url, base, &[&program, action]);
        let response = self.send_builder(
            self.account_signed_request(HttpMethod::POST, url, body)?
                .replace_header("Content-Type", APPLICATION_JSON)
                .replace_header("Accept", APPLICATION_JSON)
                .max_response_bytes(MAX_RESPONSE_BYTES),
        )?;
        if response.status() != StatusCode::OK {
            return Err(eyre!(
                "Taira BFV execution returned HTTP {}",
                response.status()
            ));
        }
        if response.headers().get_all("content-type").iter().count() != 1
            || !Self::is_exact_json_content_type(Self::response_content_type(&response))
        {
            return Err(eyre!("Taira BFV execution requires a JSON response"));
        }
        let reply = norito::json::from_slice(response.body())?;
        verify_execution(policy, metadata, Hash::new(ciphertext), &reply)
    }
}

fn verify_execution(
    policy: &RamLfeProgramPolicy,
    metadata: (Hash, Hash, Hash),
    input_hash: Hash,
    reply: &RamLfeExecuteResponseDto,
) -> Result<TairaBfvExecution> {
    let receipt = reply
        .receipt
        .clone()
        .into_signed_receipt()
        .map_err(|error| eyre!(error))?;
    receipt.verify_signature(&policy.resolver_public_key)?;
    let p = &receipt.payload;
    let program_id = norito::encode_canonical(&policy.program_id)?;
    if p.program_id != policy.program_id
        || p.backend != policy.backend
        || p.verification_mode != policy.verification_mode
        || (
            p.program_digest,
            p.parameter_digest,
            p.evaluation_key_digest,
        ) != metadata
        || p.associated_data_hash != Hash::new(program_id)
        || p.input_ciphertext_hash != input_hash
    {
        return Err(eyre!(
            "Taira BFV receipt differs from the program, genesis or encrypted request"
        ));
    }
    let output = hex::decode(&reply.opaque_output)?;
    let output_hash = ram_lfe_output_hash(&output);
    if p.output_ciphertext_hash != output_hash || p.output_hash != output_hash {
        return Err(eyre!("Taira BFV receipt differs from the encrypted output"));
    }
    let (opaque_hash, receipt_hash) = taira_bfv_output_hashes(&policy.commitment, &output)?;
    let expected =
        RamLfeExecuteResponseDto::from_execution(&receipt, &output, opaque_hash, receipt_hash)?;
    if *reply != expected {
        return Err(eyre!(
            "Taira BFV response differs from its canonical receipt and result"
        ));
    }
    let frame: BfvIdentifierCiphertext = norito::decode_canonical(&output)?;
    if frame.slots.is_empty()
        || frame.slots.len() > iroha_crypto::RAM_LFE_BFV_IDENTIFIER_SLOT_COUNT
        || (policy.backend == RamLfeBackend::BfvAffineV1 && frame.slots.len() != Hash::LENGTH)
    {
        return Err(eyre!("invalid Taira BFV output slot count"));
    }
    let parameters = iroha_crypto::ram_lfe_bfv_parameters_v1();
    for slot in &frame.slots {
        iroha_crypto::validate_ciphertext(&parameters, slot)?;
    }
    let now_ms = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let expires = p
        .expires_at_ms
        .ok_or_else(|| eyre!("missing BFV receipt expiry"))?;
    if p.executed_at_ms == 0
        || p.executed_at_ms > now_ms
        || expires <= now_ms
        || expires - p.executed_at_ms > 120_000
    {
        return Err(eyre!("invalid or expired Taira BFV receipt lease"));
    }
    Ok(TairaBfvExecution {
        output_ciphertext: output,
        receipt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{
        evidence_http_tests::{
            base_url, capture_requests, client_with_base_url, json_response, with_mock_http,
        },
        tests::assert_canonical_account_signed_json_request,
    };
    use iroha_crypto::{
        BfvEvaluationKeyBundle, ClientRequest, RamLfeVerificationMode,
        bfv_affine_policy_commitment, bfv_programmed_policy_commitment,
        default_bfv_programmed_hidden_program, evaluate_taira_bfv_with_hidden_program,
        taira_bfv_key_material, try_bfv_programmed_public_parameters,
    };
    use iroha_data_model::ram_lfe::{
        RamLfeAttestationPayload, RamLfeExecutionReceiptPayload, RamLfeReceiptAttestation,
    };
    use iroha_torii_shared::TAIRA_CHAIN_ID;

    const TEST_SEED: [u8; 32] = [0x59; 32];

    fn fixture(programmed: bool) -> (Client, RamLfeProgramPolicy, KeyPair) {
        let mut client = client_with_base_url(base_url().join("gateway/").unwrap());
        client.chain = TAIRA_CHAIN_ID.into();
        client.account_chain_discriminant = TAIRA_CHAIN_DISCRIMINANT;
        let signer = KeyPair::try_from_seed(vec![0x61; 32], Algorithm::MlDsa87).unwrap();
        let id = "test_bfv".parse().unwrap();
        let aad = norito::encode_canonical(&id).unwrap();
        let (encryption, _, relinearization_key) =
            taira_bfv_key_material(TAIRA_CHAIN_ID, 63, &TEST_SEED, &aad).unwrap();
        let commitment = if programmed {
            let public = try_bfv_programmed_public_parameters(
                encryption,
                BfvEvaluationKeyBundle {
                    relinearization_key,
                    rotation_keys: Vec::new(),
                    galois_keys: Vec::new(),
                    bootstrap_key: None,
                },
            )
            .unwrap();
            bfv_programmed_policy_commitment(
                &TEST_SEED,
                &norito::encode_canonical(&public).unwrap(),
            )
        } else {
            bfv_affine_policy_commitment(
                &TEST_SEED,
                &norito::encode_canonical(&encryption).unwrap(),
            )
        }
        .unwrap();
        let mut policy = RamLfeProgramPolicy::new(
            id,
            client.account.clone(),
            commitment.backend,
            RamLfeVerificationMode::Signed,
            commitment,
            signer.public_key().clone(),
        );
        policy.active = true;
        (client, policy, signer)
    }

    #[test]
    fn taira_bfv_signs_encrypted_input_and_checks_the_response_locally() {
        for programmed in [false, true] {
            let (client, policy, signer) = fixture(programmed);
            let expected = client.clone();
            let trusted = policy.clone();
            let result = with_mock_http(
                move |sent| {
                    assert_eq!(sent.method, HttpMethod::POST);
                    assert_eq!(
                        sent.url.path(),
                        "/gateway/v1/ram-lfe/programs/test_bfv/execute"
                    );
                    assert_eq!(sent.max_response_bytes, MAX_RESPONSE_BYTES);
                    assert_canonical_account_signed_json_request(&expected, &sent);
                    let body: TairaBfvRequest = norito::json::from_slice(&sent.body)?;
                    let ciphertext = hex::decode(&body.input_ciphertext_hex)?;
                    assert_eq!(hex::encode_upper(&ciphertext), body.input_ciphertext_hex);
                    let input_hash = Hash::new(&ciphertext);
                    let aad = norito::encode_canonical(&trusted.program_id)?;
                    let evaluated = evaluate_taira_bfv_with_hidden_program(
                        TAIRA_CHAIN_ID,
                        &TEST_SEED,
                        &trusted.commitment,
                        &ClientRequest {
                            normalized_input: ciphertext,
                            associated_data: aad.clone(),
                        },
                        programmed
                            .then(default_bfv_programmed_hidden_program)
                            .as_ref(),
                    )?;
                    let metadata = taira_bfv_execution_metadata(
                        &trusted,
                        &expected.chain,
                        &expected.network_id,
                    )
                    .unwrap();
                    let (program_digest, parameter_digest, evaluation_key_digest) = metadata;
                    let executed_at_ms =
                        u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
                    let output_hash = ram_lfe_output_hash(&evaluated.output);
                    let payload = RamLfeExecutionReceiptPayload {
                        program_id: trusted.program_id.clone(),
                        backend: trusted.backend,
                        verification_mode: trusted.verification_mode,
                        input_ciphertext_hash: input_hash,
                        output_ciphertext_hash: output_hash,
                        output_hash,
                        associated_data_hash: Hash::new(aad),
                        program_digest,
                        parameter_digest,
                        evaluation_key_digest,
                        executed_at_ms,
                        expires_at_ms: Some(executed_at_ms + 30_000),
                    };
                    let signature = payload.sign_attestation(signer.private_key())?;
                    let receipt = RamLfeExecutionReceipt {
                        payload,
                        attestation: RamLfeReceiptAttestation::Signed(signature),
                    };
                    let response = RamLfeExecuteResponseDto::from_execution(
                        &receipt,
                        &evaluated.output,
                        evaluated.opaque_id,
                        evaluated.receipt_hash,
                    )?;
                    let foreign = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                        Hash::new(b"another genesis"),
                    ));
                    let different_network =
                        taira_bfv_execution_metadata(&trusted, &expected.chain, &foreign).unwrap();
                    assert!(
                        verify_execution(&trusted, different_network, input_hash, &response)
                            .is_err()
                    );
                    assert!(
                        verify_execution(
                            &trusted,
                            metadata,
                            Hash::new(b"another input"),
                            &response
                        )
                        .is_err()
                    );
                    let changes: [fn(&mut RamLfeExecuteResponseDto); 4] = [
                        |r: &mut RamLfeExecuteResponseDto| {
                            r.receipt.attestation.signature =
                                Some("01".repeat(iroha_crypto::ML_DSA_87_SIGNATURE_BYTES))
                        },
                        |r: &mut RamLfeExecuteResponseDto| r.opaque_output = "00".to_owned(),
                        |r: &mut RamLfeExecuteResponseDto| r.receipt_hash.clear(),
                        |r: &mut RamLfeExecuteResponseDto| r.program_id_canonical.clear(),
                    ];
                    for change in changes {
                        let mut altered = response.clone();
                        change(&mut altered);
                        assert!(
                            verify_execution(&trusted, metadata, input_hash, &altered).is_err()
                        );
                    }
                    let mut expired = receipt;
                    expired.payload.executed_at_ms = 1;
                    expired.payload.expires_at_ms = Some(2);
                    expired.attestation = RamLfeReceiptAttestation::Signed(
                        expired.payload.sign_attestation(signer.private_key())?,
                    );
                    let stale = RamLfeExecuteResponseDto::from_execution(
                        &expired,
                        &evaluated.output,
                        evaluated.opaque_id,
                        evaluated.receipt_hash,
                    )?;
                    assert!(verify_execution(&trusted, metadata, input_hash, &stale).is_err());
                    Ok(json_response(
                        StatusCode::OK,
                        &norito::json::to_json(&response)?,
                    ))
                },
                |transport| {
                    client
                        .with_test_http_transport(transport)
                        .execute_taira_bfv_program(&policy, b"test")
                },
            )
            .unwrap();
            assert_eq!(result.receipt.payload.backend, policy.backend);
            assert_eq!(
                ram_lfe_output_hash(&result.output_ciphertext),
                result.receipt.payload.output_hash
            );
        }
    }

    #[test]
    fn taira_bfv_rejects_other_networks_inactive_and_non_owner_policies_before_io() {
        let (client, policy, _) = fixture(false);
        let (_, requests) = capture_requests(json_response(StatusCode::OK, "{}"), |transport| {
            let client = client.with_test_http_transport(transport);
            let mut other = client.clone();
            other.chain = "taira".into();
            assert!(other.execute_taira_bfv_program(&policy, b"test").is_err());
            let mut wrong = policy.clone();
            wrong.active = false;
            assert!(client.execute_taira_bfv_program(&wrong, b"test").is_err());
            wrong.active = true;
            wrong.owner = AccountId::new(policy.resolver_public_key.clone());
            assert!(client.execute_taira_bfv_program(&wrong, b"test").is_err());
            assert!(client.execute_taira_bfv_program(&policy, &[]).is_err());
        });
        assert!(requests.is_empty());
    }
}
