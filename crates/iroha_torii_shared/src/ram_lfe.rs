//! Account-signed RAM-LFE execution, receipt verification and Taira public test inputs.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use iroha_crypto::{Hash, RamLfeBackend, RamLfeVerificationMode, Signature};
use iroha_data_model::NetworkId;
use iroha_data_model::ram_lfe::{
    RamLfeExecutionReceipt, RamLfeExecutionReceiptPayload, RamLfeProgramId,
    RamLfeReceiptAttestation,
};
use norito::derive::{JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize};

/// Maximum JSON body size for a registered Taira BFV execution.
pub const TAIRA_BFV_MAX_BODY_BYTES: usize = 512 * 1024;

/// Canonical encrypted test input for a registered BFV program on Taira.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct TairaBfvRequest {
    /// Uppercase hex of a complete canonical Norito BfvIdentifierCiphertext frame.
    pub input_ciphertext_hex: String,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoSerialize,
    NoritoDeserialize,
    norito::NoritoSchema,
)]
/// Successful response emitted by `/v1/ram-lfe/programs/{program_id}/execute`.
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_torii::routing::RamLfeExecuteResponseDto")]
pub struct RamLfeExecuteResponseDto {
    /// Canonical program name.
    pub program_id: String,
    /// Original native canonical `ProgramId` frame in uppercase hex (at most 4096 bytes).
    pub program_id_canonical: String,
    /// Backend opaque digest of the evaluation.
    pub opaque_hash: String,
    /// Backend receipt digest of the evaluation.
    pub receipt_hash: String,
    /// Uppercase hexadecimal bytes of the opaque output.
    pub opaque_output: String,
    /// Domain-separated output hash.
    pub output_hash: String,
    /// Hash of the canonical program ID.
    pub associated_data_hash: String,
    /// Execution timestamp in Unix milliseconds.
    pub executed_at_ms: u64,
    #[norito(skip_serializing_if = "Option::is_none")]
    /// Original expiration timestamp in Unix milliseconds.
    pub expires_at_ms: Option<u64>,
    /// Registered backend tag.
    pub backend: String,
    /// Receipt attestation mode.
    pub verification_mode: String,
    /// Public execution receipt.
    pub receipt: RamLfeExecutionReceiptDto,
}

impl RamLfeExecuteResponseDto {
    /// Project the signed fields and backend result into the public execution response.
    ///
    /// # Errors
    /// Rejects receipts outside signed mode or an unencodable program ID.
    pub fn from_execution(
        receipt: &RamLfeExecutionReceipt,
        output: &[u8],
        opaque_hash: Hash,
        receipt_hash: Hash,
    ) -> Result<Self, norito::core::Error> {
        if receipt.payload.verification_mode != RamLfeVerificationMode::Signed
            || !matches!(&receipt.attestation, RamLfeReceiptAttestation::Signed(_))
        {
            return Err(norito::core::Error::InvalidValue {
                context: "expected a signed RAM-LFE receipt",
            });
        }
        let program_id = norito::encode_canonical(&receipt.payload.program_id)?;
        let receipt = RamLfeExecutionReceiptDto::from(receipt);
        let payload = &receipt.payload;
        Ok(Self {
            program_id: payload.program_id.clone(),
            program_id_canonical: hex::encode_upper(program_id),
            opaque_hash: opaque_hash.to_string(),
            receipt_hash: receipt_hash.to_string(),
            opaque_output: hex::encode_upper(output),
            output_hash: payload.output_hash.clone(),
            associated_data_hash: payload.associated_data_hash.clone(),
            executed_at_ms: payload.executed_at_ms,
            expires_at_ms: payload.expires_at_ms,
            backend: payload.backend.clone(),
            verification_mode: payload.verification_mode.clone(),
            receipt,
        })
    }
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoSerialize,
    NoritoDeserialize,
    norito::NoritoSchema,
)]
/// Canonical public RAM-LFE execution receipt payload.
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_torii::routing::RamLfeExecutionReceiptPayloadDto")]
pub struct RamLfeExecutionReceiptPayloadDto {
    /// Canonical program name.
    pub program_id: String,
    /// Digest binding the program commitment.
    pub program_digest: String,
    /// Registered backend tag.
    pub backend: String,
    /// Receipt attestation mode.
    pub verification_mode: String,
    /// Commitment to the evaluated input.
    pub input_ciphertext_hash: String,
    /// Commitment to the output bytes.
    pub output_ciphertext_hash: String,
    /// Digest of the registered parameters.
    pub parameter_digest: String,
    /// Digest binding the registered evaluation keys.
    pub evaluation_key_digest: String,
    /// Domain-separated output hash.
    pub output_hash: String,
    /// Hash of the canonical program ID.
    pub associated_data_hash: String,
    /// Execution timestamp in Unix milliseconds.
    pub executed_at_ms: u64,
    #[norito(skip_serializing_if = "Option::is_none")]
    /// Original expiration timestamp in Unix milliseconds.
    pub expires_at_ms: Option<u64>,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoSerialize,
    NoritoDeserialize,
    norito::NoritoSchema,
)]
/// Public receipt attestation union.
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_torii::routing::RamLfeReceiptAttestationDto")]
pub struct RamLfeReceiptAttestationDto {
    /// Attestation discriminator.
    pub kind: String,
    #[norito(skip_serializing_if = "Option::is_none")]
    /// Uppercase hexadecimal signature for a signed receipt.
    pub signature: Option<String>,
    #[norito(skip_serializing_if = "Option::is_none")]
    /// Backend identifier for a proof attestation.
    pub proof_backend: Option<String>,
    #[norito(skip_serializing_if = "Option::is_none")]
    /// Base64 proof payload for a proof attestation.
    pub proof_b64: Option<String>,
}

#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoSerialize,
    NoritoDeserialize,
    norito::NoritoSchema,
)]
/// Canonical public RAM-LFE execution receipt.
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_torii::routing::RamLfeExecutionReceiptDto")]
pub struct RamLfeExecutionReceiptDto {
    /// Payload covered by the attestation.
    pub payload: RamLfeExecutionReceiptPayloadDto,
    /// Resolver signature or proof envelope.
    pub attestation: RamLfeReceiptAttestationDto,
}

impl From<&RamLfeExecutionReceiptPayload> for RamLfeExecutionReceiptPayloadDto {
    fn from(payload: &RamLfeExecutionReceiptPayload) -> Self {
        RamLfeExecutionReceiptPayloadDto {
            program_id: payload.program_id.to_string(),
            program_digest: payload.program_digest.to_string(),
            backend: payload.backend.as_str().to_owned(),
            verification_mode: match payload.verification_mode {
                RamLfeVerificationMode::Signed => "signed",
                RamLfeVerificationMode::Proof => "proof",
            }
            .to_owned(),
            input_ciphertext_hash: payload.input_ciphertext_hash.to_string(),
            output_ciphertext_hash: payload.output_ciphertext_hash.to_string(),
            parameter_digest: payload.parameter_digest.to_string(),
            evaluation_key_digest: payload.evaluation_key_digest.to_string(),
            output_hash: payload.output_hash.to_string(),
            associated_data_hash: payload.associated_data_hash.to_string(),
            executed_at_ms: payload.executed_at_ms,
            expires_at_ms: payload.expires_at_ms,
        }
    }
}

impl From<&RamLfeReceiptAttestation> for RamLfeReceiptAttestationDto {
    fn from(attestation: &RamLfeReceiptAttestation) -> Self {
        match attestation {
            RamLfeReceiptAttestation::Signed(signature) => RamLfeReceiptAttestationDto {
                kind: "signed".to_owned(),
                signature: Some(hex::encode_upper(signature.payload())),
                proof_backend: None,
                proof_b64: None,
            },
            RamLfeReceiptAttestation::Proof(proof) => RamLfeReceiptAttestationDto {
                kind: "proof".to_owned(),
                signature: None,
                proof_backend: Some(proof.backend.clone()),
                proof_b64: Some(BASE64_STANDARD.encode(&proof.bytes)),
            },
        }
    }
}

impl From<&RamLfeExecutionReceipt> for RamLfeExecutionReceiptDto {
    fn from(receipt: &RamLfeExecutionReceipt) -> Self {
        RamLfeExecutionReceiptDto {
            payload: (&receipt.payload).into(),
            attestation: (&receipt.attestation).into(),
        }
    }
}

impl RamLfeExecutionReceiptDto {
    /// Reconstruct the native signed statement without trusting any response-supplied keys.
    /// Callers verify the signature against the active policy and check the signed commitments.
    ///
    /// # Errors
    /// Rejects malformed identifiers, tags and mixed attestations. Digests must be
    /// unprefixed lowercase hex and the ML-DSA-87 signature must be uppercase hex.
    pub fn into_signed_receipt(self) -> Result<RamLfeExecutionReceipt, &'static str> {
        let attestation = self.attestation;
        if self.payload.verification_mode != "signed"
            || attestation.kind != "signed"
            || attestation.proof_backend.is_some()
            || attestation.proof_b64.is_some()
        {
            return Err("expected a signed RAM-LFE receipt");
        }
        let signature = attestation
            .signature
            .filter(|value| {
                value.len() == 2 * iroha_crypto::ML_DSA_87_SIGNATURE_BYTES
                    && value
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
            })
            .ok_or("expected an ML-DSA-87 receipt signature")?;
        let signature =
            Signature::try_from_hex(signature).map_err(|_| "invalid RAM-LFE receipt signature")?;
        let p = self.payload;
        let program_id: RamLfeProgramId = p
            .program_id
            .parse()
            .map_err(|_| "invalid RAM-LFE program_id")?;
        if program_id.to_string() != p.program_id {
            return Err("noncanonical RAM-LFE program_id");
        }
        let backend = [
            RamLfeBackend::HkdfSha3_512PrfV1,
            RamLfeBackend::BfvAffineV1,
            RamLfeBackend::BfvProgrammedV1,
        ]
        .into_iter()
        .find(|backend| backend.as_str() == p.backend)
        .ok_or("unknown RAM-LFE backend")?;
        let hash = |value: &str| {
            if value.len() != 2 * Hash::LENGTH
                || !value
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            {
                return Err("noncanonical RAM-LFE receipt hash");
            }
            value
                .parse::<Hash>()
                .map_err(|_| "invalid RAM-LFE receipt hash")
        };
        Ok(RamLfeExecutionReceipt {
            payload: RamLfeExecutionReceiptPayload {
                program_id,
                backend,
                verification_mode: RamLfeVerificationMode::Signed,
                program_digest: hash(&p.program_digest)?,
                parameter_digest: hash(&p.parameter_digest)?,
                evaluation_key_digest: hash(&p.evaluation_key_digest)?,
                input_ciphertext_hash: hash(&p.input_ciphertext_hash)?,
                output_ciphertext_hash: hash(&p.output_ciphertext_hash)?,
                associated_data_hash: hash(&p.associated_data_hash)?,
                output_hash: hash(&p.output_hash)?,
                executed_at_ms: p.executed_at_ms,
                expires_at_ms: p.expires_at_ms,
            },
            attestation: RamLfeReceiptAttestation::Signed(signature),
        })
    }
}

/// Input to `POST /v1/ram-lfe/taira/affine`. The node sees the challenge in clear.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct TairaAffineRequest {
    /// Exact genesis identity bound by the account signature.
    pub network_id: NetworkId,
    /// Public test vector of 32 bytes, in lowercase hex. Never send secrets.
    pub challenge: String,
}

/// Public check of a single evaluation. This has no receipt or proof semantics.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct TairaAffineResponse {
    /// Serving network's genesis identity.
    pub network_id: NetworkId,
    /// Echo of the public challenge.
    pub challenge: String,
    /// Exact RNS-BGV parameter identity in lowercase hex.
    pub profile_identity: String,
    /// The 32 opened affine outputs in emission order, each in 0..=256.
    pub output: Vec<u16>,
    /// Ciphertext level at opening.
    pub output_level: usize,
    /// Number of Galois applications performed during evaluation.
    pub galois_applications: usize,
    /// Always false. A successful exercise cannot qualify a profile.
    pub production_qualified: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taira_bfv_wire_reuses_the_signed_execution_receipt_without_losing_fields() {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::ram_lfe::RamLfeAttestationPayload;

        let signer = KeyPair::try_from_seed(vec![0x47; 32], Algorithm::MlDsa87).unwrap();
        let program_id = "public_test".parse().unwrap();
        let payload = RamLfeExecutionReceiptPayload {
            associated_data_hash: Hash::new(norito::encode_canonical(&program_id).unwrap()),
            program_id,
            program_digest: Hash::new(b"program"),
            parameter_digest: Hash::new(b"parameters"),
            evaluation_key_digest: Hash::new(b"keys"),
            input_ciphertext_hash: Hash::new(b"input"),
            output_ciphertext_hash: Hash::new(b"output ciphertext"),
            output_hash: Hash::new(b"output"),
            backend: RamLfeBackend::BfvProgrammedV1,
            verification_mode: RamLfeVerificationMode::Signed,
            executed_at_ms: 100,
            expires_at_ms: Some(200),
        };
        let signature = payload.sign_attestation(signer.private_key()).unwrap();
        let receipt = RamLfeExecutionReceipt {
            payload,
            attestation: RamLfeReceiptAttestation::Signed(signature),
        };
        let response = RamLfeExecuteResponseDto::from_execution(
            &receipt,
            b"output",
            Hash::new(b"opaque"),
            Hash::new(b"receipt"),
        )
        .unwrap();
        let body = norito::json::to_json(&response).unwrap();
        let decoded: RamLfeExecuteResponseDto = norito::json::from_str(&body).unwrap();
        assert_eq!(decoded, response);
        let project = |receipt: &RamLfeExecutionReceipt| {
            RamLfeExecuteResponseDto::from_execution(
                receipt,
                b"output",
                Hash::new(b"opaque"),
                Hash::new(b"receipt"),
            )
        };
        let mut mismatched = receipt.clone();
        mismatched.payload.verification_mode = RamLfeVerificationMode::Proof;
        assert!(project(&mismatched).is_err());
        mismatched.attestation = RamLfeReceiptAttestation::Proof(
            iroha_data_model::proof::ProofBox::new("test".to_owned(), vec![1]),
        );
        assert!(project(&mismatched).is_err());
        mismatched.payload.verification_mode = RamLfeVerificationMode::Signed;
        assert!(project(&mismatched).is_err());
        for mode in ["proof", "Signed", ""] {
            let mut mismatched = decoded.receipt.clone();
            mismatched.payload.verification_mode = mode.to_owned();
            assert_eq!(
                mismatched.into_signed_receipt().unwrap_err(),
                "expected a signed RAM-LFE receipt"
            );
        }
        let mut mixed = decoded.receipt.clone();
        mixed.attestation.proof_b64 = Some("AQ==".to_owned());
        assert!(mixed.into_signed_receipt().is_err());
        for hash in [
            "AB".repeat(Hash::LENGTH),
            format!("0x{}", "ab".repeat(Hash::LENGTH)),
        ] {
            let mut aliased = decoded.receipt.clone();
            aliased.payload.program_digest = hash;
            assert_eq!(
                aliased.into_signed_receipt().unwrap_err(),
                "noncanonical RAM-LFE receipt hash"
            );
        }
        let mut lowercase = decoded.receipt.clone();
        lowercase.attestation.signature =
            Some("ab".repeat(iroha_crypto::ML_DSA_87_SIGNATURE_BYTES));
        assert!(lowercase.into_signed_receipt().is_err());
        let native = decoded.receipt.into_signed_receipt().unwrap();
        assert_eq!(native, receipt);
        native.verify_signature(signer.public_key()).unwrap();
        let extra = body.replacen('{', r#"{"network_id":"untrusted","#, 1);
        assert!(norito::json::from_str::<RamLfeExecuteResponseDto>(&extra).is_err());
        let binary = norito::encode_canonical(&response).unwrap();
        assert_eq!(
            norito::decode_canonical::<RamLfeExecuteResponseDto>(&binary).unwrap(),
            response
        );
    }

    #[test]
    fn taira_affine_wire_contract_is_closed() {
        let request = TairaAffineRequest {
            network_id: NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                iroha_crypto::Hash::new(b"Taira affine wire test"),
            )),
            challenge: "ff".repeat(32),
        };
        let body = norito::json::to_json(&request).unwrap();
        assert_eq!(
            norito::json::from_str::<TairaAffineRequest>(&body).unwrap(),
            request
        );
        let extra = body.replacen('{', r#"{"secret":"rejected","#, 1);
        assert!(norito::json::from_str::<TairaAffineRequest>(&extra).is_err());
        let response = TairaAffineResponse {
            network_id: request.network_id,
            challenge: request.challenge,
            profile_identity: "ef".repeat(32),
            output: vec![256; 32],
            output_level: 0,
            galois_applications: 22,
            production_qualified: false,
        };
        let body = norito::json::to_vec(&response).unwrap();
        assert_eq!(
            norito::json::from_slice::<TairaAffineResponse>(&body).unwrap(),
            response
        );
        assert!(norito::json::from_slice::<TairaAffineRequest>(&body).is_err());
    }
}
