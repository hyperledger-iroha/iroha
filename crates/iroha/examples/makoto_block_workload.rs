//! Fill a disposable network's transaction payload budget for observer interoperability tests.
//! Use `measure CLIENT.toml [TOTAL_FRAMED_BYTES] [TX_COUNT]` offline, or `submit`
//! to quote the exact drafts and submit the signed cohort in one native Torii batch.

use std::env;

use eyre::{Result, WrapErr, ensure, eyre};
use iroha::{
    client::{
        AccountClient, AccountTransactionDraft, Client, FeeQuoteRequest, PreparedTransactionPayload,
    },
    config::{Config, LoadPath},
    data_model::{
        Level,
        prelude::{Executable, FeePaymentIntent, InstructionBox, Log},
    },
};
use iroha_model_base::metadata::Metadata;

// The default global block permits 16 MiB, including a 64 KiB non-transaction reserve.
const DEFAULT_TOTAL: usize = (16 * 1024 * 1024) - (64 * 1024);
const CHUNK: usize = 256 * 1024;

fn metadata(mut bytes: usize) -> Result<Metadata> {
    let mut metadata = Metadata::default();
    let mut index = 0;
    while bytes > 0 {
        let len = bytes.min(CHUNK);
        metadata.insert(
            format!("observer_pad_{index}").parse()?,
            "m".repeat(len).as_str(),
        );
        index += 1;
        bytes -= len;
    }
    Ok(metadata)
}

async fn sized_transaction(
    account: &AccountClient,
    target: usize,
    index: usize,
    submit: bool,
) -> Result<PreparedTransactionPayload> {
    let mut padding = target.saturating_sub(512);
    for _ in 0..6 {
        let instructions = Executable::from(vec![InstructionBox::from(Log::new(
            Level::INFO,
            format!("Makoto observer payload {index}"),
        ))]);
        let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
            instructions,
            FeePaymentIntent::authority(Vec::new(), None),
            metadata(padding)?,
        ))?;
        if submit {
            let quote = account
                .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
                .await
                .wrap_err("quote exact large transaction")?;
            payload.fee_payment = quote.intent;
        }
        let signed = account.sign_transaction(payload)?;
        let framed = norito::canonical_frame_len(&signed)?;
        if framed == target {
            let wire = PreparedTransactionPayload::from_transaction(&signed);
            println!(
                "transaction={index} canonical_frame_bytes={framed} submission_wire_bytes={} hash={}",
                wire.as_bytes().len(),
                wire.hash()
            );
            return Ok(wire);
        }
        padding = (target + padding)
            .checked_sub(framed)
            .ok_or_else(|| eyre!("requested frame is too small for a signed transaction"))?;
    }
    Err(eyre!(
        "could not fit transaction {index} to {target} framed bytes"
    ))
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    ensure!(
        (2..=4).contains(&args.len()) && matches!(args[0].as_str(), "measure" | "submit"),
        "usage: makoto_block_workload measure|submit CLIENT.toml [TOTAL_FRAMED_BYTES] [TX_COUNT]"
    );
    let total = args
        .get(2)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(DEFAULT_TOTAL);
    let count = args
        .get(3)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(2usize);
    ensure!(
        (1..=1024).contains(&count) && total <= 16 * 1024 * 1024 && total / count >= 512,
        "choose 1..1024 transactions of at least 512 framed bytes, up to 16 MiB total"
    );
    let submit = args[0] == "submit";
    let config = Config::load(LoadPath::Explicit(&args[1]))?;
    let account = Client::builder(config).build()?.account_client()?;
    let mut cohort = Vec::with_capacity(count);
    for index in 0..count {
        let target = total / count + usize::from(index < total % count);
        cohort.push(sized_transaction(&account, target, index, submit).await?);
    }
    if submit {
        let hashes = account
            .submit_prepared_transaction_payload_batch(&cohort)
            .await?;
        println!(
            "torii_accepted={} total_canonical_frame_bytes={total}",
            hashes.len()
        );
    } else {
        println!(
            "measured={} total_canonical_frame_bytes={total}",
            cohort.len()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn offline_signed_transaction_has_the_requested_framed_extent() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/client.toml");
        let config = Config::load(LoadPath::Explicit(path)).unwrap();
        let account = Client::builder(config)
            .build()
            .unwrap()
            .account_client()
            .unwrap();
        let target = 300_005;
        let prepared = sized_transaction(&account, target, 2, false).await.unwrap();
        let wire_len = prepared.as_bytes().len();
        assert_eq!(
            iroha::data_model::transaction::SignedTransaction::canonical_frame_len_from_wire_len_v1(
                wire_len
            ),
            Some(target)
        );
    }

    #[test]
    fn metadata_spreads_padding_across_bounded_values() {
        let metadata = metadata(CHUNK + 12).unwrap();
        let lengths: Vec<_> = metadata
            .iter()
            .map(|(_, value)| value.as_ref().len())
            .collect();
        assert_eq!(lengths, vec![CHUNK, 12]);
        assert!(super::metadata(0).unwrap().iter().next().is_none());
    }
}
