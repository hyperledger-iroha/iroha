//! Compare stock signed historical-block responses over HTTP and WebSocket on loopback.

use std::{
    env, fs,
    num::NonZeroU64,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use eyre::{Result, ensure, eyre};
use futures_util::StreamExt;
use iroha::{
    client::{
        Client, PreparedTransactionPayload, canonical_network_request_signature_message,
        canonical_request_account_header_value, canonical_request_public_key_header_value,
        canonical_request_signature_header_value,
    },
    config::{Config, LoadPath},
    crypto::Signature,
    data_model::block::proofs::AUTHENTICATED_BLOCK_PROOFS_MAX_BLOCK_WIRE_BYTES_V1,
};
use iroha_torii_shared::ErrorEnvelope;
use rand::{TryRng, rngs::SysRng};

fn decode_error(mime: Option<&str>, bytes: &[u8]) -> Result<ErrorEnvelope> {
    let media = mime.and_then(|s| s.split(';').next()).unwrap_or("");
    match media {
        "application/json" => Ok(norito::json::from_slice(bytes)?),
        "application/x-norito" => Ok(norito::decode_canonical(bytes)?),
        _ => Err(eyre!("unexpected error content type {media}")),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if let [mode, file, digest] = args.as_slice()
        && mode == "confirm-transaction"
    {
        let block = iroha::data_model::block::decode_framed_signed_block(&fs::read(file)?)?;
        let mut transactions = block.external_transactions();
        let tx = transactions
            .next()
            .ok_or_else(|| eyre!("missing submitted transaction"))?;
        ensure!(
            transactions.next().is_none(),
            "unexpected extra external transaction"
        );
        tx.verify_signature()?;
        let actual = PreparedTransactionPayload::from_transaction(tx)
            .hash()
            .to_string();
        ensure!(
            &actual == digest,
            "committed signed transaction differs from Torii admission"
        );
        let (_, output) = block
            .network_execution_output_at(0)
            .ok_or_else(|| eyre!("missing execution output"))?;
        ensure!(
            output.result().as_ref().is_ok(),
            "committed transaction was rejected"
        );
        println!("applied {actual}");
        return Ok(());
    }
    if let [mode, config, port, first, last, directory] = args.as_slice()
        && mode == "stream"
    {
        let mut config = Config::load(LoadPath::Explicit(config))?;
        ensure!(
            config.torii_api_url.host_str() == Some("127.0.0.1"),
            "expected a loopback origin"
        );
        config
            .torii_api_url
            .set_port(Some(port.parse()?))
            .map_err(|()| eyre!("invalid port"))?;
        let first: NonZeroU64 = first.parse()?;
        let last: NonZeroU64 = last.parse()?;
        ensure!(first <= last, "inverted block interval");
        let account = Client::builder(config).build()?.account_client()?;
        let mut stream = account.blocks().subscribe(first).await?;
        let directory = std::path::Path::new(directory);
        fs::create_dir(directory)?;
        for height in first.get()..=last.get() {
            let block = stream
                .next()
                .await
                .ok_or_else(|| eyre!("stream closed at H{height}"))??;
            ensure!(
                block.header().height().get() == height,
                "stream returned a different height"
            );
            let original = block.encode_wire()?;
            fs::write(directory.join(format!("{height}.wire")), &original)?;
            println!(
                "{height} {} {}",
                original.len(),
                stream
                    .last_message_bytes()
                    .ok_or_else(|| eyre!("missing stream length"))?
            );
        }
        stream.close().await?;
        return Ok(());
    }
    let [config, port, height, output] = args.as_slice() else {
        return Err(eyre!(
            "usage: makoto_ledger_block CLIENT_TOML PORT HEIGHT PUBLIC_RESPONSE_FILE"
        ));
    };
    let config = Config::load(LoadPath::Explicit(config))?;
    let height: NonZeroU64 = height.parse()?;
    ensure!(
        config.torii_api_url.host_str() == Some("127.0.0.1"),
        "expected a loopback origin"
    );
    let mut url = config
        .torii_api_url
        .join(&format!("/v1/ledger/block/{height}"))?;
    url.set_port(Some(port.parse()?))
        .map_err(|()| eyre!("invalid port"))?;
    let mut nonce = [0_u8; 12];
    SysRng.try_fill_bytes(&mut nonce)?;
    let nonce = hex::encode(nonce);
    let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let message = canonical_network_request_signature_message(
        &config.network_id,
        &http::Method::GET,
        &url,
        &[],
        now,
        &nonce,
    )?;
    let signature = Signature::try_new(config.key_pair.private_key(), &message)?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(180))
        .build()?;
    let mut response = http
        .get(url)
        .header("accept", "application/x-norito")
        .header(
            "x-iroha-account",
            canonical_request_account_header_value(&config.account)?,
        )
        .header(
            "x-iroha-signature",
            canonical_request_signature_header_value(&signature)?,
        )
        .header(
            "x-iroha-public-key",
            canonical_request_public_key_header_value(config.key_pair.public_key())?,
        )
        .header("x-iroha-timestamp-ms", now.to_string())
        .header("x-iroha-nonce", nonce)
        .send()
        .await?;
    let status = response.status();
    let mut headers = std::collections::BTreeMap::new();
    for name in [
        "content-type",
        "content-length",
        "cache-control",
        "x-iroha-error-code",
        "x-request-id",
        "retry-after",
    ] {
        if let Some(value) = response.headers().get(name) {
            headers.insert(name.to_owned(), value.to_str()?.to_owned());
        }
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            chunk.len() <= AUTHENTICATED_BLOCK_PROOFS_MAX_BLOCK_WIRE_BYTES_V1 - bytes.len(),
            "response exceeds stock carrier bound"
        );
        bytes.extend_from_slice(&chunk);
    }
    fs::write(output, &bytes)?;
    let err = if status.is_success() {
        None
    } else {
        Some(decode_error(
            headers.get("content-type").map(String::as_str),
            &bytes,
        )?)
    };
    println!(
        "{}",
        norito::json::to_string(&norito::json!({
            "height": (height.get()), "status": (status.as_u16()), "headers": headers,
            "response_bytes": (bytes.len()), "error": err,
        }))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_error_reports_use_the_declared_response_format() {
        let example = ErrorEnvelope::new("block_proof_capacity_exceeded", "SourceWireBytes");
        let wire = norito::encode_canonical(&example).unwrap();
        let json = norito::json::to_string(&example).unwrap();
        assert_eq!(
            decode_error(Some("application/x-norito"), &wire)
                .unwrap()
                .code,
            example.code
        );
        assert_eq!(
            decode_error(Some("application/json; charset=utf-8"), json.as_bytes())
                .unwrap()
                .message,
            example.message
        );
        assert!(decode_error(Some("application/json"), &wire).is_err());
        assert!(decode_error(Some("text/plain"), json.as_bytes()).is_err());
    }
}
