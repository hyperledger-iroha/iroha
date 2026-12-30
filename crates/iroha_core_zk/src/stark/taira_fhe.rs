//! STARK statement bindings for transparent SoraCloud BFV tests on Taira.
//!
//! This proves the binding of a public statement under its registered verifier key.
//! Core separately checks the BFV opening with a publicly known test secret. Neither
//! the opening nor the ciphertext provides confidentiality on this profile.

use iroha_crypto::Hash;
use iroha_data_model::{
    proof::{ProofAttachment, ProofBox, VerifyingKeyBox, VerifyingKeyId},
    soracloud::{
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1,
        SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1,
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    },
    zk::{BackendTag, OpenVerifyEnvelope, StarkFriOpenProofV1},
};
use iroha_plonk::verification_attempt::{codec_attempt, completed_result};

use super::*;

const TRANSCRIPT: &str = "iroha:taira:soracloud:bfv:public-opening:shared-paths:v1";

// In a binary FRI fold the two input leaves share every sibling above
// the first level. The output at index j is one of the next fold's two
// inputs. This transcript has one canonical spelling for both shared paths.
fn encode_shared_paths(bytes: &[u8]) -> Result<Vec<u8>, StarkProofProductionError> {
    let mut native: StarkVerifyEnvelopeV1 =
        norito::core::classify_decode_attempt(|| norito::decode_canonical(bytes))?;
    for step in native.proof.queries.iter_mut().flatten() {
        step.path_y1.siblings.truncate(1);
        step.path_z.dirs.clear();
        step.path_z.siblings.clear();
    }
    Ok(norito::core::classify_decode_attempt(|| {
        norito::encode_canonical(&native)
    })?)
}

// Bound the geometry before copying any path. Work backwards so each
// reconstructed output uses a complete, size-checked next-layer opening.
// The ordinary verifier then checks every index, hash, fold and commitment.
fn restore_shared_paths(native: &mut StarkVerifyEnvelopeV1, limits: &StarkVerifierLimits) -> bool {
    let Some(layers) = validate_params(
        &native.params,
        native.proof.commits.roots.len(),
        native.proof.queries.len(),
        limits,
    ) else {
        return false;
    };
    for chain in &mut native.proof.queries {
        if chain.len() != layers {
            return false;
        }
        let mut next: Option<&FoldDecommitV1> = None;
        for (index, step) in chain.iter_mut().rev().enumerate() {
            let depth = index + 1;
            if !merkle_path_depth_ok(&step.path_y0, depth, limits)
                || step.path_y1.siblings.len() != 1
                || !step.path_z.dirs.is_empty()
                || !step.path_z.siblings.is_empty()
            {
                return false;
            }
            step.path_y1
                .siblings
                .extend_from_slice(&step.path_y0.siblings[1..]);
            if !merkle_path_depth_ok(&step.path_y1, depth, limits) {
                return false;
            }
            if let Some(fold) = next {
                step.path_z = if step.j % 2 == 0 {
                    fold.path_y0.clone()
                } else {
                    fold.path_y1.clone()
                };
            }
            next = Some(step);
        }
    }
    true
}

struct Statement {
    circuit_id: String,
    schema: &'static [u8],
    vk_hash: [u8; Hash::LENGTH],
    params: StarkFriParamsV1,
    public_digest: GoldilocksDigest384V1,
}

fn statement(
    chain_id: &str,
    vk: &VerifyingKeyBox,
    hash: Hash,
) -> Result<Statement, crate::VerificationAttemptError<String>> {
    if chain_id != iroha_primitives::chain_id::TAIRA_CHAIN_ID
        || vk.backend != STARK_FRI_PROFILE_ID_V1
    {
        return Err(
            "public BFV openings require Taira and its canonical STARK backend"
                .to_owned()
                .into(),
        );
    }
    let payload = decode_stark_fri_verifying_key_v1(&vk.bytes)?;
    let circuit_id = payload.circuit_id.as_str();
    let schema = match circuit_id {
        SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1 => {
            SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1
        }
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1 => {
            SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1
        }
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1 => {
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1
        }
        _ => return Err("unrecognized Taira BFV opening circuit".to_owned().into()),
    };
    validate_stark_fri_canonical_verifying_key_payload(&payload, circuit_id, "Taira BFV")?;
    let vk_hash = crate::hash_vk(vk);
    let inputs = [vec![<[u8; Hash::LENGTH]>::from(hash)]];
    let params = StarkFriParamsV1 {
        version: payload.version,
        n_log2: payload.n_log2,
        blowup_log2: payload.blowup_log2,
        fold_arity: payload.fold_arity,
        queries: payload.queries,
        merkle_arity: payload.merkle_arity,
        domain_tag: crate::stark_open_verify_domain_tag_current(
            &vk.backend,
            circuit_id,
            vk_hash,
            schema,
            &inputs,
        ),
    };
    validate_generic_binding_air_domain(&params)?;
    let public_digest = crate::stark_open_verify_air_public_digest_current(
        &vk.backend,
        circuit_id,
        vk_hash,
        schema,
        &inputs,
    )?;
    Ok(Statement {
        circuit_id: payload.circuit_id,
        schema,
        vk_hash,
        params,
        public_digest,
    })
}

/// Build a Taira-only input, public-key or zero-refresh statement attachment.
/// Use only synthetic public values. All participants can open the corresponding ciphertexts.
///
/// # Errors
/// Rejects other chains, unsupported circuits, invalid keys and failed proof generation.
pub fn prove_statement(
    chain_id: &str,
    vk: &VerifyingKeyBox,
    hash: Hash,
) -> Result<ProofAttachment, StarkProofProductionError> {
    let binding = statement(chain_id, vk, hash)?;
    let native = prove_stark_fri_air_envelope_bytes_for_validated_circuit(
        binding.params,
        TRANSCRIPT.to_owned(),
        format!("{}:{}", vk.backend, binding.circuit_id),
        binding.public_digest,
    )?;
    let open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![hash.into()]],
        envelope_bytes: encode_shared_paths(&native)?,
    };
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        binding.circuit_id.clone(),
        binding.vk_hash,
        binding.schema.to_vec(),
        norito::core::classify_decode_attempt(|| norito::encode_canonical(&open))?,
    );
    let bytes = norito::core::classify_decode_attempt(|| norito::encode_canonical(&envelope))?;
    let mut attachment = ProofAttachment::new_ref(
        vk.backend.clone(),
        ProofBox::new(vk.backend.clone(), bytes),
        VerifyingKeyId::new(vk.backend.clone(), binding.circuit_id),
    );
    attachment.envelope_hash = Some(Hash::new(&attachment.proof.bytes).into());
    attachment.vk_commitment = Some(binding.vk_hash);
    Ok(attachment)
}

/// Verify the Taira STARK statement binding after registry checks. Callers must
/// separately validate the public BFV opening for the same statement.
///
/// # Errors
/// Returns local decode refusals. Completed verification failures return `Ok(false)`.
pub fn verify_statement(
    chain_id: &str,
    vk: &VerifyingKeyBox,
    hash: Hash,
    envelope: &OpenVerifyEnvelope,
    limits: &StarkVerifierLimits,
) -> Result<bool, crate::VerificationRefusal> {
    let Some(binding) = completed_result(statement(chain_id, vk, hash))? else {
        return Ok(false);
    };
    if envelope.backend != BackendTag::Stark
        || envelope.circuit_id != binding.circuit_id
        || envelope.vk_hash != binding.vk_hash
        || envelope.public_inputs != binding.schema
        || !envelope.aux.is_empty()
    {
        return Ok(false);
    }
    let Some(open): Option<StarkFriOpenProofV1> = completed_result(codec_attempt(
        || norito::decode_canonical(&envelope.proof_bytes),
        |_| (),
    ))?
    else {
        return Ok(false);
    };
    if open.version != 1
        || open.public_inputs != [vec![<[u8; Hash::LENGTH]>::from(hash)]]
        || envelope_exceeds_limit(open.envelope_bytes.len(), limits)
    {
        return Ok(false);
    }
    let Some(mut native): Option<StarkVerifyEnvelopeV1> = completed_result(codec_attempt(
        || norito::decode_canonical(&open.envelope_bytes),
        |_| (),
    ))?
    else {
        return Ok(false);
    };
    if native.transcript_label != TRANSCRIPT
        || !bfv_full_bootstrap_stark_air_params_match_v1(&native.params, &binding.params)
        || native.proof.air.is_none()
        || !restore_shared_paths(&mut native, limits)
    {
        return Ok(false);
    }
    let domain = 1_usize << binding.params.n_log2;
    let Some(rows) = (0..domain)
        .map(|index| stark_air_row(index, &binding.public_digest))
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(false);
    };
    let explicit = StarkAirExplicitVerificationContext {
        circuit_id: &format!("{}:{}", vk.backend, binding.circuit_id),
        public_digest: &binding.public_digest,
        rows: &rows,
        composition_values: &vec![0; domain],
        base_indices: None,
    };
    Ok(verify_decoded_stark_fri_envelope_with_context(
        &native,
        limits,
        StarkAirVerificationContext::Explicit(&explicit),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_primitives::chain_id::TAIRA_CHAIN_ID;

    #[test]
    fn taira_fhe_statement_binds_chain_key_hash_and_openings() {
        let key = |id: &str| {
            let payload = StarkFriVerifyingKeyV1 {
                version: 1,
                circuit_id: id.to_owned(),
                n_log2: STARK_FRI_CONSENSUS_MIN_N_LOG2,
                blowup_log2: STARK_FRI_CONSENSUS_MIN_BLOWUP_LOG2,
                fold_arity: 2,
                queries: STARK_FRI_CONSENSUS_MIN_QUERIES,
                merkle_arity: 2,
            };
            VerifyingKeyBox::new(
                STARK_FRI_PROFILE_ID_V1.into(),
                norito::encode_canonical(&payload).unwrap(),
            )
        };
        let hash = Hash::new(b"Taira public input");
        let vk = key(SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1);
        assert!(prove_statement("other", &vk, hash).is_err());
        assert!(prove_statement(TAIRA_CHAIN_ID, &key("other"), hash).is_err());
        let proof = prove_statement(TAIRA_CHAIN_ID, &vk, hash).unwrap();
        // A refresh carries two key statements under the 1 MiB block budget.
        assert!(
            proof.proof.bytes.len() < 512 * 1024,
            "proof bytes {}",
            proof.proof.bytes.len()
        );
        let mut envelope: OpenVerifyEnvelope =
            norito::decode_canonical(&proof.proof.bytes).unwrap();
        let limits = StarkVerifierLimits::default();
        let verify = |chain: &str, vk: &VerifyingKeyBox, hash, env: &OpenVerifyEnvelope| {
            verify_statement(chain, vk, hash, env, &limits).unwrap()
        };
        assert!(verify(TAIRA_CHAIN_ID, &vk, hash, &envelope));
        assert!(!verify("other", &vk, hash, &envelope));
        assert!(!verify(TAIRA_CHAIN_ID, &vk, Hash::new(b"other"), &envelope));
        let other_key = key(SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1);
        assert!(!verify(TAIRA_CHAIN_ID, &other_key, hash, &envelope));
        let mut open: StarkFriOpenProofV1 =
            norito::decode_canonical(&envelope.proof_bytes).unwrap();
        assert!(!verify_stark_fri_envelope_with_limits(&open.envelope_bytes, &limits).unwrap());
        let mut native: StarkVerifyEnvelopeV1 =
            norito::decode_canonical(&open.envelope_bytes).unwrap();
        let mut expanded = native.clone();
        assert!(restore_shared_paths(&mut expanded, &limits));
        assert_eq!(
            encode_shared_paths(&norito::encode_canonical(&expanded).unwrap()).unwrap(),
            open.envelope_bytes,
        );
        assert!(!restore_shared_paths(&mut expanded, &limits));
        let mut malformed = native.clone();
        malformed.proof.queries[0][0].path_y1.siblings.clear();
        assert!(!restore_shared_paths(&mut malformed, &limits));
        let mut malformed = native.clone();
        malformed.proof.queries[0].pop();
        assert!(!restore_shared_paths(&mut malformed, &limits));
        native.proof.air.as_mut().unwrap().openings[0].row[0] ^= 1;
        open.envelope_bytes = norito::encode_canonical(&native).unwrap();
        envelope.proof_bytes = norito::encode_canonical(&open).unwrap();
        assert!(!verify(TAIRA_CHAIN_ID, &vk, hash, &envelope));
    }
}
