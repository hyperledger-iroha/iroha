//! Pipeline observations shared by Rust and mobile payment readers.

use std::num::NonZeroU64;

use eyre::{Result, WrapErr as _, eyre};
use http::{Response, StatusCode};
use iroha_crypto::HashOf;
use iroha_data_model::transaction::{SignedTransaction, error::TransactionRejectionReason};
use iroha_torii_shared::PipelineTransactionStatusResponse;
use norito::derive::JsonSerialize;

use crate::media::{exact_single_response_header, is_exact_json_content_type};

/// Maximum size of a transaction status response, including any error envelope.
pub const PIPELINE_TRANSACTION_STATUS_RESPONSE_MAX_BYTES: usize = 64 * 1024;

/// Transaction pipeline/confirmation status resolved from Torii.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize)]
#[norito(tag = "kind", content = "content")]
pub enum TxConfirmationStatus {
    /// Transaction is still queued locally.
    Queued,
    /// Transaction was approved for a block, optionally with the block height.
    Approved(Option<NonZeroU64>),
    /// Transaction reached Kura persistence.
    Committed,
    /// Transaction was applied successfully.
    Applied,
    /// Transaction was rejected, optionally with a structured rejection reason.
    Rejected(Option<TransactionRejectionReason>),
    /// Transaction expired before execution.
    Expired,
}

/// Project a Torii status into its typed kind, leaving a private rejection reason undisclosed.
#[must_use]
pub fn tx_confirmation_status_from_pipeline_response(
    payload: &PipelineTransactionStatusResponse,
) -> Option<TxConfirmationStatus> {
    tx_confirmation_status_from_kind(
        &payload.status.kind,
        None,
        payload.status.block_height.and_then(NonZeroU64::new),
    )
}
fn tx_confirmation_status_from_kind(
    kind: &str,
    rejection: Option<TransactionRejectionReason>,
    block_height: Option<NonZeroU64>,
) -> Option<TxConfirmationStatus> {
    match kind {
        "Queued" => Some(TxConfirmationStatus::Queued),
        "Approved" => Some(TxConfirmationStatus::Approved(block_height)),
        "Committed" => Some(TxConfirmationStatus::Committed),
        "Applied" => Some(TxConfirmationStatus::Applied),
        "Rejected" => Some(TxConfirmationStatus::Rejected(rejection)),
        "Expired" => Some(TxConfirmationStatus::Expired),
        _ => None,
    }
}
fn is_canonical_signed_transaction_hash_text(value: &str) -> bool {
    value.len() == iroha_crypto::Hash::LENGTH * 2
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        && value.as_bytes().last().is_some_and(|byte| {
            matches!(byte, b'1' | b'3' | b'5' | b'7' | b'9' | b'b' | b'd' | b'f')
        })
}
/// Check the signed transaction hash, scope, source and status of a pipeline observation.
///
/// Even a state-resolved status requires independent finality evidence for payment recovery.
///
/// # Errors
/// Returns a binding or protocol error for a malformed or mismatched observation.
pub fn validate_pipeline_status_response(
    payload: &PipelineTransactionStatusResponse,
    expected_hash: HashOf<SignedTransaction>,
    expected_scope: &str,
) -> Result<TxConfirmationStatus> {
    let expected_hash = expected_hash.to_string();
    if !is_canonical_signed_transaction_hash_text(&payload.hash) {
        return Err(eyre!(
            "pipeline status hash must be exactly 64 lowercase hexadecimal digits with the Iroha hash marker set"
        ));
    }
    if payload.hash != expected_hash {
        return Err(crate::error::Error::ResponseBinding {
            operation: "pipeline.transaction_status",
            field: "hash",
        }
        .into());
    }
    if payload.scope != expected_scope {
        return Err(eyre!(
            "pipeline status response scope must be exactly `{expected_scope}`, got `{}`",
            payload.scope,
        ));
    }
    if !matches!(payload.resolved_from.as_str(), "cache" | "queue" | "state") {
        return Err(eyre!(
            "pipeline status response resolved_from must be exactly cache|queue|state, got `{}`",
            payload.resolved_from
        ));
    }
    let status = tx_confirmation_status_from_pipeline_response(payload).ok_or_else(|| {
        eyre!(
            "unsupported pipeline status kind `{}` for transaction {expected_hash}",
            payload.status.kind
        )
    })?;
    if status == TxConfirmationStatus::Applied
        && payload.resolved_from == "state"
        && !matches!(payload.status.block_height, Some(1..))
    {
        return Err(eyre::Report::new(crate::Error::ResponseBinding {
            operation: "pipeline.transaction_status",
            field: "status.block_height",
        })
        .wrap_err(format!(
            "state-resolved Applied requires a positive block height for transaction {expected_hash}"
        )));
    }
    Ok(status)
}

/// Require an exact, typed HTTP 404 for the requested transaction and lookup scope.
///
/// A missing status says nothing about whether the transaction executed.
///
/// # Errors
/// Rejects a generic error, ambiguous response metadata or a different lookup identity.
pub fn validate_pipeline_status_absence(
    resp: &Response<Vec<u8>>,
    hash: HashOf<SignedTransaction>,
    scope: &str,
) -> Result<()> {
    if resp.status() != StatusCode::NOT_FOUND {
        return Err(eyre!("pipeline status absence requires HTTP 404"));
    }
    let content_type = exact_single_response_header(resp, "content-type")
        .wrap_err("invalid pipeline status absence Content-Type")?;
    if !is_exact_json_content_type(content_type) {
        return Err(eyre!("pipeline status absence requires application/json"));
    }
    if resp.body().len() > iroha_torii_shared::PIPELINE_TRANSACTION_STATUS_NOT_FOUND_MAX_BYTES {
        return Err(eyre!("pipeline status absence exceeds its bound"));
    }
    let envelope: iroha_torii_shared::ErrorEnvelope = norito::json::from_slice(resp.body())
        .wrap_err("failed to decode pipeline status absence ErrorEnvelope")?;
    if envelope.code() != iroha_torii_shared::PIPELINE_TRANSACTION_STATUS_NOT_FOUND_CODE
        || !envelope
            .details
            .as_ref()
            .and_then(|details| details.pipeline_transaction_status_not_found.as_ref())
            .is_some_and(|absence| absence.matches(&hash, scope))
    {
        return Err(eyre!(
            "pipeline status HTTP 404 code `{}` does not establish absence for the exact requested hash and scope",
            envelope.code()
        ));
    }
    Ok(())
}
