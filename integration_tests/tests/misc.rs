//! Miscellaneous integration coverage for status endpoints and helpers.
use eyre::{Result, ensure};
use integration_tests::sandbox;
use iroha::{
    blocking,
    client::{AccountTransactionDraft, FeeQuoteRequest, WireFormatPreference},
};
use iroha_model_base::domain::DomainId;
use iroha_test_network::*;
use iroha_torii_shared::status::Status;
use sandbox::start_network_async_or_skip;
fn status_eq_excluding_uptime_and_queue(lhs: &Status, rhs: &Status) -> bool {
    lhs.peers == rhs.peers
        && lhs.blocks == rhs.blocks
        && lhs.blocks_non_empty == rhs.blocks_non_empty
        && lhs.txs_approved == rhs.txs_approved
        && lhs.txs_rejected == rhs.txs_rejected
        && lhs.view_changes == rhs.view_changes
}

// Public requests must negotiate the requested encoding and classify HTTP
// errors before decoding. Only a diagnostic GET can be retried here.
async fn public_status(client: &blocking::Client, format: WireFormatPreference) -> Result<Status> {
    let mut builder = client.client().to_builder().api_token(None);
    builder.headers.clear();
    builder.operator_key_pair = None;
    builder.wire_format_preference = format;
    let public = builder.build()?;
    crate::status_poll::read_once(public.torii_request_timeout(), || async {
        Ok(public.status().get().await?)
    })
    .await
}

async fn check(client: &blocking::Client, min_blocks_non_empty: u64) -> Result<()> {
    let status_json = public_status(client, WireFormatPreference::JsonOnly).await?;
    let api = client.client();
    let status_norito = crate::status_poll::read_once(api.torii_request_timeout(), || async {
        Ok(api.status().get().await?)
    })
    .await?;
    assert!(status_eq_excluding_uptime_and_queue(
        &status_json,
        &status_norito
    ));
    assert!(
        status_json.blocks_non_empty >= min_blocks_non_empty,
        "expected blocks_non_empty >= {min_blocks_non_empty}, got {}",
        status_json.blocks_non_empty
    );
    Ok(())
}
#[tokio::test]
async fn misc_status_endpoints_smoke() -> Result<()> {
    let Some(network) = start_network_async_or_skip(
        NetworkBuilder::new().with_block_cadence(std::time::Duration::from_secs(2)),
        stringify!(misc_status_endpoints_smoke),
    )
    .await?
    else {
        return Ok(());
    };
    let client = network.client();
    // ensure_blocks_observes_genesis_progress
    network.ensure_blocks(1).await?;
    // json_and_norito_statuses_equality
    check(&client, 1).await?;
    let domain: DomainId = DomainId::try_new("lookingglass", "universal")?;
    let account = client.account_client();
    let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
        [domain_setup_instruction(
            &domain,
            client.client().account(),
        )?],
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        iroha_model_base::metadata::Metadata::default(),
    ))?;
    let quote = account
        .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
        .await?;
    ensure!(
        payload
            .fee_payment
            .has_same_payer_and_gas_bound(&quote.intent),
        "domain setup fee quote must preserve the selected payer and gas bound"
    );
    payload.fee_payment = quote.intent;
    let transaction = account.sign_transaction(payload)?;
    account.submit_transaction_and_wait(&transaction).await?;
    if sandbox::handle_result(
        network.ensure_blocks(2).await,
        stringify!(misc_status_endpoints_smoke),
    )?
    .is_none()
    {
        return Ok(());
    }
    check(&client, 2).await?;
    // server API version
    let response = client.client().status().version().await?;
    let version: u64 = response
        .parse()
        .expect("server API version should be a positive integer");
    assert!(version >= 1);
    public_status(&client, WireFormatPreference::NoritoOnly).await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn public_status_retries_typed_busy_before_decoding_and_rejects_bad_responses() -> Result<()>
{
    use iroha::http::{HttpTransport, Response, TransportFuture, TransportRequest};
    use iroha_crypto::{Hash, HashOf};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    #[derive(Debug, Default)]
    struct Reads(AtomicUsize);
    impl HttpTransport for Reads {
        fn send_blocking(&self, _: TransportRequest) -> Result<Response<Vec<u8>>> {
            panic!("expected an async status read")
        }

        fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
            Box::pin(async move {
                assert_eq!(request.method, iroha::http::Method::GET);
                assert_eq!(request.url.path(), "/status");
                assert!(request.body.is_empty());
                let attempt = self.0.fetch_add(1, Ordering::Relaxed);
                let accept = request
                    .headers
                    .iter()
                    .find(|(name, _)| name == "accept")
                    .unwrap();
                let json = Response::builder().header("content-type", "application/json");
                let status = Status {
                    blocks: 2,
                    blocks_non_empty: 2,
                    ..Status::default()
                };
                if attempt != 2 {
                    assert_eq!(accept.1, "application/json");
                }
                Ok(match attempt {
                    0 => json
                        .status(503)
                        .header(
                            "x-iroha-reject-code",
                            iroha::StatusFailureReason::StateBusy.code(),
                        )
                        .header("retry-after", "1")
                        .body(b"{}".to_vec())?,
                    1 => json.status(200).body(norito::json::to_vec(&status)?)?,
                    2 => {
                        assert_eq!(accept.1, "application/x-norito");
                        Response::builder()
                            .status(200)
                            .header("content-type", "application/x-norito")
                            .body(norito::to_bytes(&status)?)?
                    }
                    3 => json.status(503).body(b"{}".to_vec())?,
                    4 => json.status(200).body(b"{}".to_vec())?,
                    _ => panic!("unexpected status retry"),
                })
            })
        }
    }

    let config = iroha::config::Config {
        chain: "status-observation-test".into(),
        network_id: iroha_data_model::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::prehashed([0xA5; Hash::LENGTH]),
        )),
        key_pair: iroha_test_samples::ALICE_KEYPAIR.clone(),
        account: iroha_test_samples::ALICE_ID.clone(),
        account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
        http_transport_policy: iroha::config::HttpTransportPolicy::Ordinary,
        torii_api_url: "http://status-observation.invalid/".parse().unwrap(),
        torii_request_timeout: Duration::from_secs(2),
        basic_auth: None,
        api_token: None,
        transaction_add_nonce: false,
        transaction_ttl: Duration::from_secs(5),
        transaction_status_timeout: Duration::from_secs(10),
        sorafs_alias_cache: iroha::config::AliasCache::default().into_policy(),
        sorafs_anonymity_policy: iroha_service_model::soranet::AnonymityPolicy::default(),
        sorafs_rollout_phase: iroha_service_model::soranet::RolloutPhase::default(),
    };
    let reads = Arc::new(Reads::default());
    let client = blocking::Client::with_http_transport(config, reads.clone())?;
    let start = tokio::time::Instant::now();
    let json = public_status(&client, WireFormatPreference::JsonOnly).await?;
    assert_eq!(start.elapsed(), Duration::from_secs(1));
    assert_eq!(json.blocks_non_empty, 2);
    let binary = public_status(&client, WireFormatPreference::NoritoOnly).await?;
    assert!(status_eq_excluding_uptime_and_queue(&json, &binary));
    let error = public_status(&client, WireFormatPreference::JsonOnly)
        .await
        .unwrap_err();
    assert!(matches!(
        error.downcast_ref::<iroha::Error>(),
        Some(iroha::Error::StatusUnavailable { reason: None, .. })
    ));
    let error = public_status(&client, WireFormatPreference::JsonOnly)
        .await
        .unwrap_err();
    assert!(matches!(
        error.downcast_ref::<iroha::Error>(),
        Some(iroha::Error::Decode { .. })
    ));
    assert_eq!(reads.0.load(Ordering::Relaxed), 5);
    Ok(())
}
