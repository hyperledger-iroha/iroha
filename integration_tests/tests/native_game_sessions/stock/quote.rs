//! Test-only desktop authorization of a fee quote on the disposable Stock network.
//! The wallet signs a canonical POST for the unsigned draft. A second, independent
//! approval is required for the transaction containing the resulting fee intent.

use super::*;
use iroha_data_model::{account::AuthorityWitness, transaction::TransactionPayload};
use iroha_torii_shared::{
    FeeQuoteRequest as QuoteBody, FeeQuoteResponse, route_catalog::fees::QUOTE_PATH,
};

const MAX_QUOTE_BODY: usize = 1024 * 1024;
const MAX_QUOTE_RESPONSE: usize = 64 * 1024;

pub(super) async fn quote(
    client: &Client,
    payload: &TransactionPayload,
    key: &PublicKey,
    exchange: &PrivateDirectory,
) -> Result<FeePaymentIntent> {
    let network = client.client().network_id();
    ensure!(
        payload.network_id() == Some(network)
            && key.algorithm() == Algorithm::MlDsa
            && payload.authority() == &AccountId::new(key.clone()),
        "Stock draft differs from the desktop network or controller"
    );
    let url = client.client().endpoint().join(QUOTE_PATH)?;
    ensure!(
        url.scheme() == "http"
            && matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/v1/fees/quote"
            && url.query().is_none()
            && url.fragment().is_none(),
        "Stock desktop fee quote requires a loopback test endpoint"
    );
    let body = norito::json::to_vec(&QuoteBody {
        payload: payload.clone(),
        authority_witness: AuthorityWitness::try_from_key(key)?,
    })?;
    ensure!(body.len() <= MAX_QUOTE_BODY, "oversized Stock quote draft");
    let timestamp_ms = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis(),
    )?;
    let nonce = format!("stock-quote-{timestamp_ms}");
    let message = canonical_network_request_signature_message(
        network,
        &reqwest::Method::POST,
        &url,
        &body,
        timestamp_ms,
        &nonce,
    )?;
    // Publish the body first. The wallet constructs the signed message itself
    // from the original bytes, its fixed route and this one use of the nonce.
    exchange.write_atomic("quote-body.json", &body, PublishMode::CreateNew)?;
    exchange.write_atomic(
        "quote.json",
        &norito::json::to_vec(&norito::json!({
            "network_hex": (hex::encode(network.encode())),
            "timestamp_ms": (timestamp_ms),
            "nonce": (nonce.clone())
        }))?,
        PublishMode::CreateNew,
    )?;
    let auth = super::signature(exchange, "quote-signature.bin").await?;
    auth.verify(key, &message)?;
    // The signature authorizes one HTTP request. Never replay it on retry.
    let mut response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header(
            "x-iroha-account",
            canonical_request_account_header_value(payload.authority())?,
        )
        .header(
            "x-iroha-public-key",
            canonical_request_public_key_header_value(key)?,
        )
        .header(
            "x-iroha-timestamp-ms",
            canonical_request_timestamp_header_value(timestamp_ms)?,
        )
        .header("x-iroha-nonce", nonce)
        .header(
            "x-iroha-signature",
            canonical_request_signature_header_value(&auth)?,
        )
        .body(body)
        .send()
        .await?;
    ensure!(
        response.status() == reqwest::StatusCode::OK,
        "Stock desktop fee quote failed with {}",
        response.status()
    );
    // Torii's JSON response layer adds the explicit UTF-8 charset.
    // Reject ambiguous fields, combined values and other media types.
    let media = response.headers().get_all("content-type");
    let mut values = media.iter();
    ensure!(
        matches!(
            values.next().map(|value| value.as_bytes()),
            Some(b"application/json" | b"application/json; charset=utf-8")
        ) && values.next().is_none(),
        "expected one UTF-8 JSON content type for the Stock fee quote"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            chunk.len() <= MAX_QUOTE_RESPONSE.saturating_sub(bytes.len()),
            "oversized Stock fee quote response"
        );
        bytes.extend_from_slice(&chunk);
    }
    let quote: FeeQuoteResponse = norito::json::from_slice(&bytes)?;
    quote.validate_for_draft(payload).map_err(|e| eyre!(e))?;
    Ok(quote.intent)
}
