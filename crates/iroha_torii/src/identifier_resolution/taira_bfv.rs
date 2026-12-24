//! Encrypted input and encrypted output for owner-authenticated Taira program executions.
//! This path never issues an identifier opening or accepts a client-supplied draft.

use super::*;
use crate::{
    SharedAppState, acquire_query_admission, identifier_conversion_error,
    identifier_execution_error, identifier_internal_error, panic_recovery,
};
use iroha_crypto::ram_lfe::evaluate_taira_bfv_with_hidden_program;
use iroha_data_model::ram_lfe::{RamLfeExecutionReceipt, taira_bfv_execution_metadata};
use iroha_torii_shared::ram_lfe::TairaBfvRequest;

fn parse_ciphertext(body: &[u8]) -> Result<Vec<u8>, crate::Error> {
    let request: TairaBfvRequest = norito::json::from_slice(body)
        .map_err(|_| identifier_conversion_error("expected only input_ciphertext_hex"))?;
    let encoded = request.input_ciphertext_hex;
    let invalid =
        || identifier_conversion_error("input_ciphertext_hex requires uppercase hex bytes");
    if encoded.is_empty() || encoded.bytes().any(|byte| byte.is_ascii_lowercase()) {
        return Err(invalid());
    }
    hex::decode(encoded).map_err(|_| invalid())
}

/// Evaluate only after authenticating the exact body and checking the ledger owner.
/// The worker retains admission even if the client disconnects during evaluation.
pub(crate) async fn execute(
    app: &SharedAppState,
    resolver: &IdentifierResolutionService,
    policy: &RamLfeProgramPolicy,
    body: axum::body::Bytes,
) -> Result<(RamLfeExecutionDraft, RamLfeExecutionReceipt), crate::Error> {
    let runtime = resolver
        .runtime(policy)
        .map_err(|err| identifier_execution_error(&err))?;
    if runtime.signer.public_key() != &policy.resolver_public_key {
        return Err(identifier_execution_error(
            &IdentifierResolutionError::SignerMismatch,
        ));
    }
    let admission = acquire_query_admission(app, true).await?;
    let policy = policy.clone();
    let chain_id = app.state.chain_id_ref().clone();
    let network_id = *app.state.network_id_ref();
    let task = panic_recovery::spawn_blocking_recoverable(move || {
        let _admission = admission;
        let request = ClientRequest {
            normalized_input: parse_ciphertext(&body)?,
            associated_data: program_id_bytes(&policy.program_id),
        };
        // Validate the serving chain, published profile and signing authorities
        // against the same snapshot used to derive the signed receipt metadata.
        let (program_digest, parameter_digest, evaluation_key_digest) =
            taira_bfv_execution_metadata(&policy, &chain_id, &network_id)
                .map_err(|error| identifier_internal_error(error.to_string()))?;
        let hidden_program =
            (policy.backend == RamLfeBackend::BfvProgrammedV1).then_some(&runtime.hidden_program);
        let evaluated = evaluate_taira_bfv_with_hidden_program(
            chain_id.as_str(),
            runtime.secret.as_ref(),
            &policy.commitment,
            &request,
            hidden_program,
        )
        .map_err(|err| match err {
            RamLfeError::TranscriptEncoding(_)
            | RamLfeError::Bfv(_)
            | RamLfeError::EmptyInput
            | RamLfeError::InputTooLarge => {
                identifier_conversion_error("invalid BFV ciphertext for the registered program")
            }
            _ => identifier_execution_error(&err.into()),
        })?;
        let output_hash = ram_lfe_output_hash(&evaluated.output);
        let executed_at_ms =
            owner_prf::owner_prf_now_ms().map_err(|err| identifier_execution_error(&err))?;
        let expires_at_ms = runtime
            .receipt_ttl_ms
            .and_then(|ttl| executed_at_ms.checked_add(ttl));
        owner_prf::validate_owner_prf_lease_at(executed_at_ms, expires_at_ms, executed_at_ms)
            .map_err(|err| identifier_execution_error(&err))?;
        let draft = RamLfeExecutionDraft {
            output: evaluated.output,
            opaque_hash: evaluated.opaque_id,
            receipt_hash: evaluated.receipt_hash,
            executed_at_ms,
            expires_at_ms,
            backend: evaluated.backend,
            output_hash,
            input_ciphertext_hash: Hash::new(&request.normalized_input),
            output_ciphertext_hash: output_hash,
            associated_data_hash: Hash::new(&request.associated_data),
            program_digest,
            parameter_digest,
            evaluation_key_digest,
            verification_mode: policy.verification_mode,
        };
        let receipt =
            IdentifierResolutionService::sign_execution_receipt(&runtime, &policy, &draft)
                .map_err(|err| identifier_execution_error(&err))?;
        Ok((draft, receipt))
    });
    panic_recovery::join_recoverable(task)
        .await
        .map_err(|_| identifier_internal_error("BFV evaluation worker failed"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taira_bfv_rejects_ambiguous_or_plaintext_inputs() {
        assert_eq!(
            parse_ciphertext(br#"{"input_ciphertext_hex":"00AA"}"#).unwrap(),
            [0, 170]
        );
        for body in [
            r#"{"normalized_input":"alice","input_nonce":"AA"}"#,
            r#"{"input_ciphertext_hex":"AA","normalized_input":"alice"}"#,
            r#"{"input_ciphertext_hex":"AA","input_ciphertext_hex":"BB"}"#,
            r#"{"input_ciphertext_hex":""}"#,
            r#"{"input_ciphertext_hex":"aA"}"#,
            r#"{"input_ciphertext_hex":"A"}"#,
            r#"{"input_ciphertext_hex":"GG"}"#,
        ] {
            assert!(parse_ciphertext(body.as_bytes()).is_err(), "{body}");
        }
    }
}
