//! First-release identifier instructions and the exact signed Torii receipt projection.
use super::{
    ChainDiscriminantGuard, Instruction, PyNetworkId, parse_selected_account_id,
    require_non_blank_unpadded,
};
use iroha_crypto::{Hash, PublicKey, RamLfeBackend, RamLfeVerificationMode, Signature};
use iroha_data_model::{
    identifier::{
        IdentifierNormalization, IdentifierPolicy, IdentifierPolicyId, IdentifierResolutionReceipt,
        IdentifierResolutionReceiptPayload, PhoneRetailCanonicalityAttestationV1,
    },
    isi::{
        Instruction as _,
        identifier::{ClaimIdentifier, RegisterIdentifierPolicy},
        ram_lfe::RegisterRamLfeProgramPolicy,
    },
    ram_lfe::{
        RamLfeExecutionReceiptPayload, RamLfeOutputOpening, RamLfeOutputOpeningPayload,
        RamLfeProgramId, RamLfeProgramPolicy, RamLfeReceiptAttestation,
    },
};
use norito::{derive::JsonDeserialize, json};
use pyo3::{PyErr, PyResult, exceptions::PyValueError};
use std::str::FromStr;

fn invalid(reason: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(format!("invalid identifier input: {reason}"))
}

pub(super) fn literal<T: FromStr + std::fmt::Display>(text: &str) -> PyResult<T>
where
    T::Err: std::fmt::Display,
{
    let value = text.parse::<T>().map_err(invalid)?;
    if value.to_string() != text {
        return Err(invalid("expected an exact canonical literal"));
    }
    Ok(value)
}

pub(super) fn program_policy(raw: &str, discriminant: u16) -> PyResult<Instruction> {
    let _guard = ChainDiscriminantGuard::enter(discriminant);
    let policy = json::from_str::<RamLfeProgramPolicy>(raw).map_err(invalid)?;
    let supplied = json::from_str::<json::Value>(raw).map_err(invalid)?;
    if supplied != json::to_value(&policy).map_err(invalid)? {
        return Err(invalid(
            "RAM-LFE policy must contain exactly the canonical model fields",
        ));
    }
    parse_selected_account_id(
        supplied
            .get("owner")
            .and_then(json::Value::as_str)
            .ok_or_else(|| invalid("owner"))?,
        "owner",
        discriminant,
    )?;
    if policy.active {
        return Err(invalid("new RAM-LFE program policy must be inactive"));
    }
    policy
        .backend
        .require_production_support()
        .map_err(invalid)?;
    if policy.backend != policy.commitment.backend
        || policy.verification_mode != RamLfeVerificationMode::Signed
    {
        return Err(invalid(
            "expected a signed policy with a matching commitment backend",
        ));
    }
    Ok(Instruction::new(
        Box::new(RegisterRamLfeProgramPolicy { policy }).into_instruction_box(),
    ))
}

pub(super) fn policy(
    id: &str,
    owner: &str,
    normalization: &str,
    program: &str,
    attestor: Option<&str>,
    note: Option<&str>,
    discriminant: u16,
) -> PyResult<Instruction> {
    let id = literal::<IdentifierPolicyId>(id)?;
    let program_id = literal::<RamLfeProgramId>(program)?;
    let owner = parse_selected_account_id(owner, "owner", discriminant)?;
    let normalization = match normalization {
        "exact" => IdentifierNormalization::Exact,
        "lowercase_trimmed" => IdentifierNormalization::LowercaseTrimmed,
        "phone_e164" => IdentifierNormalization::PhoneE164,
        "email_address" => IdentifierNormalization::EmailAddress,
        "account_number" => IdentifierNormalization::AccountNumber,
        _ => return Err(invalid("unknown identifier normalization")),
    };
    let mut policy = IdentifierPolicy::new(id, owner, normalization, program_id);
    let phone = policy.id.is_phone_retail();
    if (policy.id.kind.as_ref() == "phone") != phone
        || (normalization == IdentifierNormalization::PhoneE164) != phone
        || (program == "phone_retail") != phone
        || attestor.is_some() != phone
    {
        return Err(invalid(
            "phone#retail requires phone_e164, phone_retail and its pinned attestor together",
        ));
    }
    if let Some(key) = attestor {
        policy = policy.with_phone_retail_attestor_public_key(literal::<PublicKey>(key)?);
    }
    if let Some(note) = note {
        require_non_blank_unpadded(note, "identifier policy note")?;
        policy = policy.with_note(note);
    }
    Ok(Instruction::new(RegisterIdentifierPolicy { policy }.into()))
}

// The public response uses flat literal identifiers and raw hashes. The model uses
// typed records. Only the original phone attestation already uses the model grammar.
#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Receipt {
    payload: Payload,
    attestation: Attestation,
    #[norito(default)]
    phone_retail_canonicality: Option<PhoneRetailCanonicalityAttestationV1>,
}

#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Attestation {
    kind: String,
    signature: String,
}

#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Payload {
    network_id: String,
    policy_id: String,
    execution: Execution,
    opening: Opening,
    opaque_id: String,
    receipt_hash: String,
    uaid: String,
    account_id: String,
}

#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Execution {
    program_id: String,
    program_digest: String,
    backend: RamLfeBackend,
    verification_mode: String,
    input_ciphertext_hash: String,
    output_ciphertext_hash: String,
    parameter_digest: String,
    evaluation_key_digest: String,
    output_hash: String,
    associated_data_hash: String,
    executed_at_ms: u64,
    expires_at_ms: u64,
}

#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Opening {
    payload: OpeningPayload,
    signature: String,
}

#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct OpeningPayload {
    program_id: String,
    input_ciphertext_hash: String,
    output_ciphertext_hash: String,
    parameter_digest: String,
    evaluation_key_digest: String,
    opened_output_hash: String,
    opened_at_ms: u64,
    expires_at_ms: u64,
}

pub(super) fn claim(
    account: &str,
    raw: &str,
    network: &PyNetworkId,
    discriminant: u16,
) -> PyResult<Instruction> {
    let _guard = ChainDiscriminantGuard::enter(discriminant);
    let response = json::from_str::<Receipt>(raw).map_err(invalid)?;
    let payload = response.payload;
    let network_id = *network.as_inner();
    if payload.account_id != account || payload.network_id != hex::encode(network_id.as_bytes()) {
        return Err(invalid(
            "receipt account or network differs from the selected identity",
        ));
    }
    let account = parse_selected_account_id(account, "account", discriminant)?;
    let policy_id = literal::<IdentifierPolicyId>(&payload.policy_id)?;
    let uaid = literal(&payload.uaid)?;
    let exec = payload.execution;
    let original = payload.opening.payload;
    exec.backend.require_production_support().map_err(invalid)?;
    if exec.verification_mode != "signed" || response.attestation.kind != "signed" {
        return Err(invalid("expected a signed owner receipt"));
    }
    if exec.program_id != original.program_id
        || exec.input_ciphertext_hash != original.input_ciphertext_hash
        || exec.output_ciphertext_hash != original.output_ciphertext_hash
        || exec.output_hash != original.opened_output_hash
        || exec.output_hash != exec.output_ciphertext_hash
        || exec.parameter_digest != original.parameter_digest
        || exec.evaluation_key_digest != original.evaluation_key_digest
        || exec.executed_at_ms != original.opened_at_ms
        || exec.expires_at_ms != original.expires_at_ms
        || original.opened_at_ms == 0
        || original.expires_at_ms <= original.opened_at_ms
        || original.expires_at_ms - original.opened_at_ms > 120_000
    {
        return Err(invalid(
            "receipt does not preserve its original opening and lease",
        ));
    }
    let execution = RamLfeExecutionReceiptPayload {
        program_id: literal(&exec.program_id)?,
        program_digest: literal(&exec.program_digest)?,
        backend: exec.backend,
        verification_mode: RamLfeVerificationMode::Signed,
        input_ciphertext_hash: literal(&exec.input_ciphertext_hash)?,
        output_ciphertext_hash: literal(&exec.output_ciphertext_hash)?,
        parameter_digest: literal(&exec.parameter_digest)?,
        evaluation_key_digest: literal(&exec.evaluation_key_digest)?,
        output_hash: literal(&exec.output_hash)?,
        associated_data_hash: literal(&exec.associated_data_hash)?,
        executed_at_ms: exec.executed_at_ms,
        expires_at_ms: Some(exec.expires_at_ms),
    };
    let opening_signature = Signature::try_from_hex(&payload.opening.signature).map_err(invalid)?;
    let signature = Signature::try_from_hex(&response.attestation.signature).map_err(invalid)?;
    if hex::encode(opening_signature.payload()) != payload.opening.signature
        || hex::encode_upper(signature.payload()) != response.attestation.signature
    {
        return Err(invalid("noncanonical receipt or opening signature"));
    }
    let opening = RamLfeOutputOpening {
        payload: RamLfeOutputOpeningPayload {
            program_id: execution.program_id.clone(),
            input_ciphertext_hash: execution.input_ciphertext_hash,
            output_ciphertext_hash: execution.output_ciphertext_hash,
            parameter_digest: execution.parameter_digest,
            evaluation_key_digest: execution.evaluation_key_digest,
            opened_output_hash: execution.output_hash,
            opened_at_ms: execution.executed_at_ms,
            expires_at_ms: execution.expires_at_ms,
        },
        signature: opening_signature,
    };
    let proof = response.phone_retail_canonicality;
    let phone = policy_id.is_phone_retail();
    if (policy_id.kind.as_ref() == "phone") != phone
        || phone != proof.is_some()
        || phone != (exec.program_id == "phone_retail")
    {
        return Err(invalid(
            "phone#retail receipt requires its canonicality attestation",
        ));
    }
    if let Some(proof) = proof.as_ref() {
        let bound = &proof.payload;
        if bound.network_id != network_id
            || bound.account_id != account
            || bound.uaid != uaid
            || bound.policy_id != policy_id
            || bound.program_id != execution.program_id
            || bound.input_ciphertext_hash != execution.input_ciphertext_hash
            || bound.output_ciphertext_hash != execution.output_ciphertext_hash
            || bound.opened_output_hash != execution.output_hash
            || bound.canonical_phone_nullifier != execution.output_hash
            || bound.issued_at_ms != execution.executed_at_ms
            || Some(bound.expires_at_ms) != execution.expires_at_ms
        {
            return Err(invalid(
                "phone attestation differs from the selected receipt",
            ));
        }
    }
    let receipt = IdentifierResolutionReceipt {
        payload: IdentifierResolutionReceiptPayload {
            network_id,
            policy_id,
            execution,
            opening,
            opaque_id: literal(&payload.opaque_id)?,
            receipt_hash: literal::<Hash>(&payload.receipt_hash)?,
            uaid,
            account_id: account.clone(),
        },
        attestation: RamLfeReceiptAttestation::Signed(signature),
        phone_retail_canonicality: proof,
    };
    Ok(Instruction::new(
        ClaimIdentifier { account, receipt }.into(),
    ))
}
