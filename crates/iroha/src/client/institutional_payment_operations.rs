//! Direct account-signed operational reads; no application ledger proxy or finality claim.
use super::*;
use iroha_torii_shared::institutional_payment_operations::{
    INSTITUTIONAL_OPERATION_RESPONSE_MAX_BYTES, InstitutionalProposalResolveV1,
    InstitutionalProposalResolvedV1, InstitutionalProposalsPageV1, InstitutionalProposalsQueryV1,
};

impl Client {
    /// Query a bounded page of one exact institutional payer's retained originals.
    /// HTTP failures remain typed; callers may reset only the exact cursor-invalid code.
    /// This result is ordinary operational state, not certified monetary completion.
    /// # Errors
    /// Request, signature, transport, typed rejection, closed JSON or native original mismatch.
    pub fn query_institutional_payment_proposals(
        &self,
        request: &InstitutionalProposalsQueryV1,
    ) -> Result<InstitutionalProposalsPageV1> {
        request.validate().map_err(|e| eyre!(e))?;
        let response = self.institutional_operational_read(
            "validation_fee.institutional.proposals.query",
            "v1/validation-fee/institutional-payment/proposals/query",
            norito::json::to_vec(request)?,
        )?;
        let decoded: InstitutionalProposalsPageV1 = norito::json::from_slice(&response)
            .map_err(|e| eyre!("invalid institutional operational page: {e}"))?;
        decoded
            .validate_for(request, self.network_id)
            .map_err(|e| eyre!(e))?;
        Ok(decoded)
    }
    /// Resolve one exact institutional original through a direct account-signed read.
    /// Explicit absence is not evidence of execution, cancellation or expiry.
    /// # Errors
    /// Request, signature, transport, typed rejection, closed JSON or native original mismatch.
    pub fn resolve_institutional_payment_proposal(
        &self,
        request: &InstitutionalProposalResolveV1,
    ) -> Result<InstitutionalProposalResolvedV1> {
        request.validate().map_err(|e| eyre!(e))?;
        let response = self.institutional_operational_read(
            "validation_fee.institutional.proposals.resolve",
            "v1/validation-fee/institutional-payment/proposals/resolve",
            norito::json::to_vec(request)?,
        )?;
        let decoded: InstitutionalProposalResolvedV1 = norito::json::from_slice(&response)
            .map_err(|e| eyre!("invalid institutional operational original: {e}"))?;
        decoded
            .validate_for(request, self.network_id)
            .map_err(|e| eyre!(e))?;
        Ok(decoded)
    }
    fn institutional_operational_read(
        &self,
        operation: &'static str,
        path: &str,
        body: Vec<u8>,
    ) -> Result<Vec<u8>> {
        let prepared = self
            .account_signed_request(
                HttpMethod::POST,
                join_torii_url(&self.torii_url, path),
                body,
            )?
            .header("Content-Type", APPLICATION_JSON)
            .header("Accept", APPLICATION_JSON)
            .build()?;
        let response = self
            .send_prepared_request(prepared)
            .map_err(|error| dispatch::transport_error(operation, error))?;
        if response.status() != StatusCode::OK {
            return Err(crate::error::http_error(operation, response).into());
        }
        let content_type = exact_single_response_header_bytes(&response, "content-type")?;
        if !Self::is_exact_json_content_type_bytes(content_type)
            || response.body().len() > INSTITUTIONAL_OPERATION_RESPONSE_MAX_BYTES
        {
            return Err(eyre!(
                "institutional operational response content type or byte bound is invalid"
            ));
        }
        Ok(response.into_body())
    }
}
