//! Bounded mobile reads for untrusted payment locators and deferred verification.

use std::num::NonZeroU64;

use eyre::{ensure, eyre};
use http::{
    Method, Response, StatusCode,
    header::{ACCEPT, CONTENT_TYPE},
};
use iroha_crypto::HashOf;
use iroha_data_model::{
    ValidationFail,
    isi::SettlementId,
    query::{
        QueryRequest, QueryResponse, SingularQueryOutputBox,
        error::{FindError, QueryExecutionFail},
        settlement::FindSettlementReceiptById,
    },
    sumeragi_finality::{MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof},
    transaction::SignedTransaction,
};
use iroha_torii_shared::{PipelineTransactionStatusResponse, route_catalog as routes};

use super::MobileAccount;
use crate::{
    client::{
        CarrierLocation, NativePaymentObservationError as ObservationError, PaymentLocator,
        PaymentProof,
    },
    media::{
        ACCEPT_NORITO_PREFERRED, APPLICATION_JSON, APPLICATION_NORITO,
        exact_single_response_header, is_exact_json_content_type, is_norito_content_type,
    },
    query::{
        QueryError, decode_query_failure, sign_and_encode,
        status::{
            PIPELINE_TRANSACTION_STATUS_RESPONSE_MAX_BYTES, validate_pipeline_status_absence,
            validate_pipeline_status_response,
        },
    },
};

#[cfg(test)]
mod tests;

const QUERY_RESPONSE_MAX_BYTES: usize = 64 * 1024 * 1024;
const FINALITY_RESPONSE_MAX_BYTES: usize = 2 * MAX_FINALITY_BLOCK_BYTES + 4 * 1024 * 1024;

impl MobileAccount {
    pub(super) async fn settlement(
        &self,
        id: &SettlementId,
    ) -> Result<Option<PaymentLocator>, ObservationError> {
        // Probe before signing. A dispatched query consumes its nonce even if no reply arrives.
        self.http
            .ensure_compatible(false)
            .await
            .map_err(QueryError::Other)?;
        let query = QueryRequest::Singular(FindSettlementReceiptById::new(id.clone()).into());
        let body = sign_and_encode(self.network_id, &self.authority, &self.key_pair, query)?;
        let request = self
            .http
            .request(Method::POST, routes::pipeline::QUERY.path())
            .map_err(QueryError::Other)?
            .header(CONTENT_TYPE, APPLICATION_NORITO)
            .header(ACCEPT, ACCEPT_NORITO_PREFERRED)
            .body(body)
            .build()
            .map_err(|error| QueryError::Other(error.into()))?;
        let response = self
            .http
            .send(request, QUERY_RESPONSE_MAX_BYTES)
            .await
            .map_err(QueryError::Other)?;
        Ok(decode_settlement(&response, id)?)
    }

    pub(super) async fn carrier(
        &self,
        hash: HashOf<SignedTransaction>,
    ) -> Result<CarrierLocation, ObservationError> {
        let route = format!(
            "{}?hash={hash}&scope=global",
            routes::pipeline::TRANSACTION_STATUS.path()
        );
        let response = self
            .get(
                &route,
                APPLICATION_JSON,
                PIPELINE_TRANSACTION_STATUS_RESPONSE_MAX_BYTES,
            )
            .await
            .map_err(ObservationError::Transport)?;
        decode_carrier(&response, hash).map_err(ObservationError::Transport)
    }

    pub(super) async fn proof(&self, height: NonZeroU64) -> Result<PaymentProof, ObservationError> {
        self.http
            .ensure_compatible(false)
            .await
            .map_err(ObservationError::Transport)?;
        let route = routes::sumeragi::BRIDGE_FINALITY
            .path()
            .replace("{height}", &height.to_string());
        let response = self
            .get(&route, APPLICATION_NORITO, FINALITY_RESPONSE_MAX_BYTES)
            .await
            .map_err(ObservationError::Transport)?;
        // PaymentHttp enforces the mobile request timeout through the final byte.
        // There is no separate operation deadline on the native mobile handle.
        Ok(PaymentProof::new(
            height,
            move || decode_proof(&response),
            || Ok(()),
        ))
    }

    async fn get(
        &self,
        route: &str,
        accept: &'static str,
        limit: usize,
    ) -> eyre::Result<Response<Vec<u8>>> {
        let request = self
            .http
            .request(Method::GET, route)?
            .header(ACCEPT, accept)
            .build()?;
        self.http.send(request, limit).await
    }
}

fn decode_canonical<T>(body: &[u8], operation: &'static str) -> crate::Result<T>
where
    T: norito::core::NoritoSerialize,
    for<'de> T: norito::core::NoritoDeserialize<'de>,
{
    norito::decode_canonical_for_admission(body, norito::canonical_decode_limits(body.len()))
        .map_err(|source| {
            crate::Error::CanonicalDecode(Box::new(crate::CanonicalDecodeFailure {
                operation,
                source,
            }))
        })
}

fn decode_settlement(
    response: &Response<Vec<u8>>,
    id: &SettlementId,
) -> Result<Option<PaymentLocator>, QueryError> {
    if response.status() != StatusCode::OK {
        return match decode_query_failure(response) {
            QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
                FindError::SettlementReceipt(missing),
            ))) if &missing == id => Ok(None),
            error => Err(error),
        };
    }
    let media = exact_single_response_header(response, "content-type")?;
    let result: QueryResponse = if is_norito_content_type(media) {
        decode_canonical(response.body(), "query.settlement_receipt")?
    } else if is_exact_json_content_type(media) {
        norito::json::from_slice(response.body())
            .map_err(|error| QueryError::Other(error.into()))?
    } else {
        return Err(QueryError::Other(eyre!(
            "invalid settlement response media type"
        )));
    };
    let QueryResponse::Singular(SingularQueryOutputBox::SettlementReceipt(receipt)) = result else {
        return Err(QueryError::UnexpectedOutput(
            "expected a singular settlement receipt".into(),
        ));
    };
    // The engine independently verifies the candidate and its original instruction.
    Ok(Some(PaymentLocator {
        height: receipt.block_height,
        block_hash: receipt.block_hash,
    }))
}

fn decode_carrier(
    response: &Response<Vec<u8>>,
    hash: HashOf<SignedTransaction>,
) -> eyre::Result<CarrierLocation> {
    if response.status() == StatusCode::NOT_FOUND {
        validate_pipeline_status_absence(response, hash, "global")?;
        return Ok(CarrierLocation::Absent);
    }
    ensure!(
        response.status() == StatusCode::OK,
        "transaction status HTTP {}",
        response.status()
    );
    ensure!(
        is_exact_json_content_type(exact_single_response_header(response, "content-type")?),
        "transaction status requires application/json"
    );
    let payload: PipelineTransactionStatusResponse = norito::json::from_slice(response.body())?;
    validate_pipeline_status_response(&payload, hash, "global")?;
    Ok(CarrierLocation::Observed(payload.status.block_height))
}

fn decode_proof(response: &Response<Vec<u8>>) -> eyre::Result<SumeragiFinalityProof> {
    const OPERATION: &str = "sumeragi.finality_proof.read";
    let invalid = |details| crate::Error::Decode {
        operation: OPERATION,
        details,
    };
    if response.status() != StatusCode::OK {
        return Err(invalid(format!("finality proof HTTP {}", response.status())).into());
    }
    let media = exact_single_response_header(response, "content-type")
        .map_err(|error| invalid(error.to_string()))?;
    if !is_norito_content_type(media) {
        return Err(invalid("finality proof requires application/x-norito".into()).into());
    }
    if !(1..=FINALITY_RESPONSE_MAX_BYTES).contains(&response.body().len()) {
        return Err(invalid("invalid finality proof length".into()).into());
    }
    Ok(decode_canonical(response.body(), OPERATION)?)
}
