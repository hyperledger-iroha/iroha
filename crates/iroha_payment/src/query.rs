//! One-shot signed Torii query requests and typed failures shared by payment and SDK readers.
#![allow(clippy::result_large_err)]

pub mod status;

use std::{
    num::NonZeroU64,
    time::{SystemTime, UNIX_EPOCH},
};

use eyre::eyre;
use http::{StatusCode, header::CONTENT_TYPE};
use iroha_crypto::KeyPair;
use iroha_data_model::{
    NetworkId, ValidationFail,
    account::AccountId,
    query::{
        QueryRequest,
        error::{FindError, QueryExecutionFail},
    },
};
use iroha_torii_shared::ErrorEnvelope;
use iroha_version::codec::EncodeVersioned;
use norito::json;

/// Signing, transport, validation or response failure for a Torii query.
#[derive(Debug, thiserror::Error)]
pub enum QueryError {
    /// A server rejection decoded from one canonical public error envelope.
    #[error("query failed; HTTP {status}; {code}: {message}")]
    Http {
        /// HTTP status returned by the server.
        status: StatusCode,
        /// Machine-readable error code from the validated envelope.
        code: String,
        /// Public diagnostic from the validated envelope.
        message: String,
    },
    /// Query validation error
    #[error("query validation error: {0}")]
    Validation(#[from] ValidationFail),
    /// Iterable query response has an invalid batch shape: {0}
    #[error("iterable query response has an invalid batch shape: {0}")]
    ResponseShape(#[from] iroha_data_model::query::builder::TypedBatchDowncastError),
    /// A structured SDK operation failure, including original canonical decoder custody.
    #[error("{0}")]
    Sdk(#[from] crate::Error),
    /// A singular query response carried an output of a different type.
    #[error("singular query response has an unexpected output type: {0}")]
    UnexpectedOutput(String),
    /// The node reported more rows than it returned and offered no continuation cursor.
    ///
    /// Torii returns only the first batch of an iterable query in its ephemeral
    /// cursor mode. Every delivered row was yielded before this error. Narrow
    /// the query or use a paginated collection request.
    #[error(
        "the node returned only part of the iterable query result and no continuation cursor{}",
        remaining_items.map_or_else(String::new, |remaining| format!(" ({remaining} more rows)"))
    )]
    Truncated {
        /// Exact number of undelivered rows, when the node reported it.
        remaining_items: Option<u64>,
    },
    /// Lower-level transport or decoding error, preserving its original diagnostic.
    ///
    /// This is an explicit source because transparent forwarding would skip an
    /// [`eyre::Report`]'s root error when exposing the source chain.
    #[error("{0}")]
    Other(#[from] eyre::Error),
}

/// Bind a query to its network, account, current time, lifetime and fresh one-shot nonce.
///
/// Dispatch the resulting versioned bytes at most once, even after a transport failure.
///
/// # Errors
/// Returns a query error if the time or lifetime is invalid, the OS cannot supply
/// a nonzero nonce, or the signing operation fails.
pub fn sign_and_encode(
    network_id: NetworkId,
    account_id: &AccountId,
    key_pair: &KeyPair,
    query: QueryRequest,
) -> Result<Vec<u8>, QueryError> {
    let creation_time_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| QueryError::Other(eyre!("system clock precedes Unix epoch: {error}")))?
        .as_millis()
        .try_into()
        .map_err(|_| QueryError::Other(eyre!("query creation time exceeds u64")))?;
    let time_to_live_ms = NonZeroU64::new(
        crate::DEFAULT_QUERY_TIME_TO_LIVE
            .as_millis()
            .try_into()
            .map_err(|_| QueryError::Other(eyre!("query TTL exceeds u64")))?,
    )
    .ok_or_else(|| QueryError::Other(eyre!("query TTL must be nonzero")))?;
    let mut nonce = [0_u8; 32];
    for _ in 0..16 {
        rand::rand_core::TryRng::try_fill_bytes(&mut rand::rngs::SysRng, &mut nonce)
            .map_err(|error| QueryError::Other(eyre!("query nonce OS RNG failed: {error}")))?;
        if nonce != [0_u8; 32] {
            break;
        }
    }
    if nonce == [0_u8; 32] {
        return Err(QueryError::Other(eyre!(
            "query nonce OS RNG repeatedly returned the forbidden all-zero value"
        )));
    }
    let with_auth = query.with_authority(
        network_id,
        account_id.clone(),
        creation_time_ms,
        time_to_live_ms,
        nonce,
    );
    let query = with_auth
        .try_sign(key_pair)
        .map_err(|err| QueryError::Other(eyre!("failed to sign query request: {err}")))?;
    Ok(query.encode_versioned())
}

/// Decode the public Torii failure contract without inventing query-store state.
/// Only a named absence code with its typed selector reports query absence.
/// Typed absence details require the matching code and HTTP 404. This observation
/// does not prove non-execution; generic status codes and diagnostics establish no state.
pub fn decode_query_failure(response: &http::Response<Vec<u8>>) -> QueryError {
    const MAX_ERROR_BYTES: usize = 64 * 1024;
    let protocol_error = |reason: &str| {
        QueryError::Other(eyre!("query HTTP {} failure {reason}", response.status()))
    };
    let content_type_values = response.headers().get_all(CONTENT_TYPE);
    let mut content_types = content_type_values.iter();
    let content_type = content_types.next().map(http::HeaderValue::as_bytes);
    if content_types.next().is_some() {
        return protocol_error("requires exactly one Content-Type header");
    }
    let body = response.body();
    if body.is_empty() || body.len() > MAX_ERROR_BYTES {
        return protocol_error("requires a nonempty error envelope of at most 65536 bytes");
    }
    let envelope = match content_type {
        Some(b"application/x-norito") => {
            match norito::decode_canonical_with_limits::<ErrorEnvelope>(
                body,
                norito::canonical_decode_limits(body.len()),
            ) {
                Ok(envelope) => envelope,
                Err(_) => return protocol_error("is not one canonical Norito ErrorEnvelope"),
            }
        }
        Some(b"application/json") => match json::from_slice::<ErrorEnvelope>(body) {
            Ok(envelope) => envelope,
            Err(_) => return protocol_error("is not one JSON ErrorEnvelope"),
        },
        _ => return protocol_error("requires application/x-norito or application/json"),
    };
    let missing_asset = envelope
        .details
        .as_ref()
        .and_then(|details| details.query_asset_not_found.as_ref());
    let missing_settlement = envelope
        .details
        .as_ref()
        .and_then(|details| details.query_settlement_receipt_not_found.as_ref());
    if missing_asset.is_some() && missing_settlement.is_some() {
        return protocol_error("carries ambiguous query absence selectors");
    }
    if envelope.code() == "query_settlement_receipt_not_found" {
        if response.status() != StatusCode::NOT_FOUND {
            return protocol_error("claims settlement receipt absence without HTTP 404");
        }
        let Some(settlement_id) = missing_settlement else {
            return protocol_error("claims settlement receipt absence without its typed identity");
        };
        return QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
            FindError::SettlementReceipt(settlement_id.clone()),
        )));
    }
    if missing_settlement.is_some() {
        return protocol_error("carries settlement receipt absence details without its named code");
    }
    if envelope.code() == "query_asset_not_found" {
        if response.status() != StatusCode::NOT_FOUND {
            return protocol_error("claims asset absence without HTTP 404");
        }
        let Some(asset_id) = missing_asset else {
            return protocol_error("claims asset absence without its typed asset identity");
        };
        return QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
            FindError::Asset(Box::new(asset_id.clone())),
        )));
    }
    if missing_asset.is_some() {
        return protocol_error("carries asset absence details without query_asset_not_found code");
    }
    // ErrorEnvelope is the node's public, redacted diagnostic. Never display
    // unparsed upstream bytes or infer ValidationFail variants from status alone.
    QueryError::Http {
        status: response.status(),
        code: envelope.code().to_owned(),
        message: envelope.message().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{
        isi::SettlementId,
        query::{SignedQuery, SingularQueryBox, settlement::FindSettlementReceiptById},
    };
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
    use iroha_torii_shared::ErrorDetails;
    use iroha_version::codec::DecodeVersioned as _;

    #[test]
    fn signed_receipt_reads_bind_the_request_and_use_distinct_nonces() {
        let network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"payment-query",
        )));
        let id = SettlementId::new(ALICE_ID.clone(), "invoice".parse().unwrap());
        let issue = || {
            let query = QueryRequest::Singular(FindSettlementReceiptById::new(id.clone()).into());
            let body = sign_and_encode(network_id, &ALICE_ID, &ALICE_KEYPAIR, query).unwrap();
            let signed = SignedQuery::decode_all_versioned(&body).unwrap();
            signed.verify_signature().unwrap();
            assert_eq!(signed.authority(), &*ALICE_ID);
            assert_eq!(signed.payload.network_id(), network_id);
            assert!(signed.payload.creation_time_ms() > 0);
            assert_eq!(
                u128::from(signed.payload.time_to_live_ms().get()),
                crate::DEFAULT_QUERY_TIME_TO_LIVE.as_millis()
            );
            assert!(matches!(
                signed.request(),
                QueryRequest::Singular(SingularQueryBox::FindSettlementReceiptById(query))
                    if query.id == id
            ));
            assert_ne!(signed.payload.nonce(), &[0; 32]);
            *signed.payload.nonce()
        };
        assert_ne!(issue(), issue());
    }

    #[test]
    fn receipt_absence_needs_a_typed_selector_and_a_not_found_status() {
        let id = SettlementId::new(ALICE_ID.clone(), "invoice".parse().unwrap());
        let envelope = ErrorEnvelope::new("query_settlement_receipt_not_found", "missing")
            .with_details(ErrorDetails {
                query_settlement_receipt_not_found: Some(id.clone()),
                ..Default::default()
            });
        for (media, body) in [
            (
                "application/x-norito",
                norito::encode_canonical(&envelope).unwrap(),
            ),
            ("application/json", json::to_vec(&envelope).unwrap()),
        ] {
            let mut response = http::Response::builder()
                .status(StatusCode::NOT_FOUND)
                .header(CONTENT_TYPE, media)
                .body(body)
                .unwrap();
            assert!(matches!(
                decode_query_failure(&response),
                QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
                    FindError::SettlementReceipt(missing)
                ))) if missing == id
            ));
            *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
            assert!(matches!(
                decode_query_failure(&response),
                QueryError::Other(_)
            ));
        }
    }
}
