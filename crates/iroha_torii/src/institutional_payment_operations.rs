//! Ordinary account-signed institutional originals; no certified monetary outcome is claimed.
use crate::{Error, JsonBody, JsonOnly, SharedAppState, check_access};
use axum::{
    extract::{ConnectInfo, Extension, State},
    http::HeaderMap,
};
use base64::Engine as _;
use iroha_core::state::{StateReadOnly, WorldReadOnly};
use iroha_data_model::account::AccountId;
use iroha_torii_shared::institutional_payment_operations::*;
use mv::storage::StorageReadOnly;
use std::ops::Bound::{Excluded, Included};

fn invalid(message: impl Into<String>) -> Error {
    Error::AppQueryValidation {
        code: "institutional_proposals_request_invalid",
        message: message.into(),
    }
}
fn unavailable(message: impl Into<String>) -> Error {
    Error::AppServiceUnavailable {
        code: "institutional_proposals_unavailable",
        message: message.into(),
    }
}
fn cursor_invalid(message: impl Into<String>) -> Error {
    Error::AppQueryValidation {
        code: "institutional_proposals_cursor_invalid",
        message: message.into(),
    }
}
fn attempt(error: iroha_core::execution_attempt::ExecutionAttemptError<String>) -> Error {
    match error {
        iroha_core::execution_attempt::ExecutionAttemptError::Rejected(message) => {
            unavailable(message)
        }
        iroha_core::execution_attempt::ExecutionAttemptError::Deferred(_) => {
            unavailable("Native operational read deferred; retry the exact original request")
        }
    }
}
fn observation(
    state: &impl StateReadOnly,
    payer: &AccountId,
    actor: &AccountId,
) -> Result<InstitutionalOperationalObservationV1, Error> {
    // The only delegated read authority is a direct current native registered signatory.
    // No domain issuer, selector, fee quote, original deadline or current admission toggle.
    let direct =
        iroha_core::institutional_fee::is_registered_signatory(state.world(), payer, actor)
            .map_err(attempt)?;
    if payer != actor && !direct {
        return Err(Error::AppForbidden { code: "institutional_fee_account_mismatch", message: "The authenticated account must be the payer or its direct current registered signatory".into() });
    }
    let spec = iroha_core::institutional_fee::operational_registered_spec(state.world(), payer)
        .map_err(attempt)?;
    let observation = InstitutionalOperationalObservationV1 {
        schema_version: 1,
        network_id: *state.network_id(),
        account_id: payer.clone(),
        observed_height: u64::try_from(state.height())
            .map_err(|_| unavailable("ledger height overflow"))?
            .to_string(),
        observed_at_ms: state.query_ledger_time_ms().to_string(),
        current_multisig_spec_base64: spec
            .map(|frame| base64::engine::general_purpose::STANDARD.encode(frame)),
    };
    observation
        .validate(*state.network_id(), payer)
        .map_err(unavailable)?;
    Ok(observation)
}
/// Read a bounded range of one exact payer's retained originals.
pub async fn query(
    State(app): State<SharedAppState>,
    Extension(verified): Extension<crate::app_auth::VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<std::net::SocketAddr>,
    JsonOnly(request): JsonOnly<InstitutionalProposalsQueryV1>,
) -> Result<JsonBody<InstitutionalProposalsPageV1>, Error> {
    check_access(
        &app,
        &headers,
        Some(remote.ip()),
        "v1/validation-fee/institutional-payment/proposals/query",
    )
    .await?;
    let after = request.validate().map_err(|e| {
        if request.cursor.is_some() {
            cursor_invalid(e)
        } else {
            invalid(e)
        }
    })?;
    let state = app.state.view();
    let observed = observation(&state, &request.account_id, &verified.account)?;
    let table = state.world().institutional_fee_proposals_v1();
    if let Some(after) = after {
        if table.get(&(request.account_id.clone(), after)).is_none() {
            return Err(cursor_invalid(
                "Exact cursor key is absent from this payer's retained history",
            ));
        }
    }
    let lower = after.map_or_else(
        || Included((request.account_id.clone(), [0; 32])),
        |key| Excluded((request.account_id.clone(), key)),
    );
    let upper = Included((request.account_id.clone(), [u8::MAX; 32]));
    let rows = table
        .range((lower, upper))
        .map(|(key, original)| (key.1, original));
    let response =
        collect_institutional_operational_page(&request, observed, rows).map_err(unavailable)?;
    Ok(JsonBody(response))
}
/// Read one exact retained occurrence. Absence does not imply cancellation or execution.
pub async fn resolve(
    State(app): State<SharedAppState>,
    Extension(verified): Extension<crate::app_auth::VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<std::net::SocketAddr>,
    JsonOnly(request): JsonOnly<InstitutionalProposalResolveV1>,
) -> Result<JsonBody<InstitutionalProposalResolvedV1>, Error> {
    check_access(
        &app,
        &headers,
        Some(remote.ip()),
        "v1/validation-fee/institutional-payment/proposals/resolve",
    )
    .await?;
    let id = request.validate().map_err(invalid)?;
    let state = app.state.view();
    let observed = observation(&state, &request.account_id, &verified.account)?;
    let original = state
        .world()
        .institutional_fee_proposals_v1()
        .get(&(request.account_id.clone(), *id.as_ref()));
    if let Some(original) = original {
        validate_institutional_operational_original(
            original,
            *state.network_id(),
            &request.account_id,
        )
        .map_err(unavailable)?;
        if original.proposal_id != id {
            return Err(unavailable(
                "Retained institutional point key differs from original",
            ));
        }
    }
    let cancellation = match (original, request.cancellation_proposal_id.as_ref()) {
        (Some(original), Some(wrapper_id)) => {
            iroha_core::institutional_fee::operational_cancellation_original(
                state.world(),
                original,
                wrapper_id,
            )
            .map_err(attempt)?
            .map(|frame| {
                let wrapper: iroha_executor_data_model::isi::multisig::MultisigProposalValue =
                    norito::decode_from_bytes(&frame).map_err(|e| unavailable(e.to_string()))?;
                Ok::<_, Error>(InstitutionalCancellationOriginalV1 {
                    proposal_id: *wrapper_id,
                    instructions_hash_hex: hex::encode(
                        iroha_crypto::HashOf::new(&wrapper.instructions).as_ref(),
                    ),
                    native_base64: base64::engine::general_purpose::STANDARD.encode(frame),
                })
            })
            .transpose()?
        }
        _ => None,
    };
    let response = InstitutionalProposalResolvedV1 {
        observation: observed,
        proposal: original.cloned(),
        cancellation,
    };
    response
        .validate_for(&request, *state.network_id())
        .map_err(unavailable)?;
    Ok(JsonBody(response))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        extract::{DefaultBodyLimit, FromRequest},
        http::{Request, StatusCode, header::CONTENT_TYPE},
    };
    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use iroha_data_model::{
        account::{MultisigMember, MultisigPolicy},
        institutional_fee::InstitutionalFeeProposalStatusV1,
    };

    fn payer() -> AccountId {
        let key = KeyPair::try_from_seed(vec![29; 32], Algorithm::Ed25519).unwrap();
        AccountId::new_multisig(
            MultisigPolicy::new(
                1,
                vec![MultisigMember::new(key.public_key().clone(), 1).unwrap()],
            )
            .unwrap(),
        )
    }
    fn body(content_type: &str, bytes: Vec<u8>) -> Request<Body> {
        let mut request = Request::builder()
            .method("POST")
            .header(CONTENT_TYPE, content_type)
            .body(Body::from(bytes))
            .unwrap();
        DefaultBodyLimit::max(16 * 1024).apply(&mut request);
        request
    }
    #[tokio::test]
    async fn institutional_json_only_extractors_admit_current_closed_requests() {
        let query = InstitutionalProposalsQueryV1 {
            schema_version: 1,
            account_id: payer(),
            statuses: vec![InstitutionalFeeProposalStatusV1::Pending],
            cursor: None,
            limit: 1,
        };
        let request = body("application/json", norito::json::to_vec(&query).unwrap());
        assert_eq!(
            JsonOnly::<InstitutionalProposalsQueryV1>::from_request(request, &())
                .await
                .unwrap()
                .0,
            query
        );
        let resolve = InstitutionalProposalResolveV1 {
            schema_version: 1,
            account_id: payer(),
            proposal_id: hex::encode(Hash::new(b"institutional-extractor-original").as_ref()),
            cancellation_proposal_id: None,
        };
        let request = body("application/json", norito::json::to_vec(&resolve).unwrap());
        assert_eq!(
            JsonOnly::<InstitutionalProposalResolveV1>::from_request(request, &())
                .await
                .unwrap()
                .0,
            resolve
        );
    }
    #[tokio::test]
    async fn institutional_json_only_extractors_refuse_binary_and_oversized_bodies() {
        for content_type in [
            "application/x-norito",
            "application/octet-stream",
            "text/plain",
        ] {
            let query = JsonOnly::<InstitutionalProposalsQueryV1>::from_request(
                body(content_type, b"not decoded".to_vec()),
                &(),
            )
            .await
            .unwrap_err();
            assert_eq!(query.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
            let resolve = JsonOnly::<InstitutionalProposalResolveV1>::from_request(
                body(content_type, b"not decoded".to_vec()),
                &(),
            )
            .await
            .unwrap_err();
            assert_eq!(resolve.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        }
        let query = JsonOnly::<InstitutionalProposalsQueryV1>::from_request(
            body("application/json", vec![b' '; 16 * 1024 + 1]),
            &(),
        )
        .await
        .unwrap_err();
        assert_eq!(query.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let resolve = JsonOnly::<InstitutionalProposalResolveV1>::from_request(
            body("application/json", vec![b' '; 16 * 1024 + 1]),
            &(),
        )
        .await
        .unwrap_err();
        assert_eq!(resolve.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
}
