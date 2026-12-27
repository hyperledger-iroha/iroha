//! Async native proof acquisition preserves the existing bounded evidence contract.

use super::*;
use crate::{
    client::{
        Client,
        evidence_http_tests::{client_with_base_url, mark_data_model_compatible},
    },
    http::{HttpTransport, Response, StatusCode, TransportFuture, TransportRequest},
    http_default::DefaultHttpTransport,
};
use iroha_data_model::sumeragi_finality::{
    SumeragiFinalityProof, test_fixtures::NativeFinalityFixture,
};
use std::sync::Mutex;
use std::{
    collections::VecDeque,
    num::NonZeroU64,
    time::{Duration, Instant},
};

#[derive(Debug)]
struct AsyncProofTransport {
    responses: Mutex<VecDeque<Response<Vec<u8>>>>,
    requests: Mutex<Vec<TransportRequest>>,
}
impl HttpTransport for AsyncProofTransport {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<Response<Vec<u8>>> {
        panic!("native payment proof acquisition must use only the owned async transport")
    }
    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| eyre::eyre!("unexpected repeated native proof request"))
        })
    }
}

fn proof() -> SumeragiFinalityProof {
    NativeFinalityFixture::start("native-payment-async-proof")
        .genesis_proof()
        .clone()
}
fn response(proof: &SumeragiFinalityProof) -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/x-norito")
        .body(norito::encode_canonical(proof).unwrap())
        .unwrap()
}
fn busy() -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::TOO_MANY_REQUESTS)
        .header("retry-after", "0")
        .body(Vec::new())
        .unwrap()
}
fn source(
    responses: impl IntoIterator<Item = Response<Vec<u8>>>,
) -> (AccountWorkflowContext, Arc<AsyncProofTransport>) {
    let transport = Arc::new(AsyncProofTransport {
        responses: Mutex::new(responses.into_iter().collect()),
        requests: Mutex::new(Vec::new()),
    });
    let client = client_with_base_url("http://mock.local/provider/v1/".parse().unwrap())
        .with_test_http_transport(DefaultHttpTransport::from_shared(transport.clone()));
    mark_data_model_compatible(&client);
    (
        AccountWorkflowContext::new(client.account_client().unwrap()).unwrap(),
        transport,
    )
}

async fn checked(
    source: &AccountWorkflowContext,
    height: NonZeroU64,
) -> Result<SumeragiFinalityProof, NativePaymentObservationError> {
    let response = source.proof(height).await?;
    let permit = Arc::new(tokio::sync::Semaphore::new(1))
        .acquire_owned()
        .await
        .unwrap();
    let (proof, ()) =
        crate::client::run_native_worker(permit, (), move || response.decode_checked()).await?;
    proof
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_payment_online_proof_uses_owned_async_transport_inside_runtime() {
    let expected = proof();
    let (source, transport) = source([response(&expected)]);
    let observed = checked(&source, NonZeroU64::MIN)
        .await
        .expect("native payment proof must be readable inside its async runtime");
    assert_eq!(observed, expected);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    let path = iroha_torii_shared::route_catalog::sumeragi::BRIDGE_FINALITY
        .path()
        .replace("{height}", "1");
    assert_eq!(
        request.url,
        crate::client::join_torii_url(source.account.client().endpoint(), &path)
    );
    assert!(request.url.path().starts_with("/provider/v1/"));
    assert_eq!(
        request.max_response_bytes,
        crate::client::SUMERAGI_FINALITY_RESPONSE_MAX_BYTES
    );
    assert_eq!(request.method, http::Method::GET);
    assert!(request.body.is_empty());
}

#[tokio::test]
async fn native_payment_http_successor_exports_only_its_authenticated_checkpoint() {
    let chain = "native-payment-async-proof";
    let fixture = NativeFinalityFixture::start(chain);
    let tip = fixture.genesis_proof();
    let selected =
        SumeragiFinalityVerifier::new(fixture.genesis(), chain, tip.committee.clone()).unwrap();
    let mut invalid = tip.clone();
    invalid.block_wire.clear();
    let (source, transport) = source([
        response(tip),
        response(tip),
        response(tip),
        response(&invalid),
    ]);
    let read = || source.proof(NonZeroU64::MIN);
    let (cursor, checkpoint, block) = read().await.unwrap().advance(1, selected.clone()).unwrap();
    assert_eq!(cursor.authenticated_height(), Some(1));
    assert_eq!(selected.authenticated_height(), None);
    assert_eq!(block.block().encode_wire().unwrap(), tip.block_wire);
    assert_eq!(
        checkpoint.encode_canonical().unwrap(),
        fixture.checkpoint().encode_canonical().unwrap()
    );
    // Re-reading a retained height must still validate this response as a witness.
    let (_, retained, verified) = read().await.unwrap().advance(1, cursor).unwrap();
    assert_eq!(retained, checkpoint);
    assert_eq!(verified.context_id(), block.context_id());
    assert!(matches!(
        read().await.unwrap().advance(2, selected.clone()),
        Err(NativePaymentObservationError::CandidateMismatch)
    ));
    assert!(matches!(
        read().await.unwrap().advance(1, selected),
        Err(NativePaymentObservationError::Transport(_))
    ));
    assert_eq!(transport.requests.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn native_payment_online_proof_rejects_wrong_height_media_and_noncanonical_frame_without_retry()
 {
    let expected = proof();
    let (source, transport) = source([response(&expected)]);
    assert!(checked(&source, NonZeroU64::new(2).unwrap()).await.is_err());
    assert_eq!(transport.requests.lock().unwrap().len(), 1);

    let mut wrong_media = response(&expected);
    wrong_media
        .headers_mut()
        .insert("content-type", "application/json".parse().unwrap());
    let (source, transport) = self::source([wrong_media]);
    assert!(checked(&source, NonZeroU64::MIN).await.is_err());
    assert_eq!(transport.requests.lock().unwrap().len(), 1);

    let mut noncanonical = response(&expected);
    noncanonical.body_mut().push(0);
    let (source, transport) = self::source([noncanonical]);
    assert!(checked(&source, NonZeroU64::MIN).await.is_err());
    assert_eq!(transport.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn native_payment_online_proof_backpressure_preserves_deadline_and_yields_runtime() {
    let expected = proof();
    let (source, transport) = source([busy(), response(&expected)]);
    let client = source
        .account
        .client()
        .with_request_deadline(Instant::now() + Duration::from_secs(5));
    let source = AccountWorkflowContext::new(client.account_client().unwrap()).unwrap();
    let read = checked(&source, NonZeroU64::MIN);
    let other_work = async {
        assert_eq!(
            transport.requests.lock().unwrap().len(),
            1,
            "proof backpressure must yield the runtime before its bounded retry"
        );
    };
    let (result, ()) = tokio::join!(read, other_work);
    assert_eq!(result.unwrap(), expected);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].url, requests[1].url);
    assert!(requests[1].timeout.unwrap() < requests[0].timeout.unwrap());
}

#[tokio::test]
async fn native_payment_online_proof_never_invents_retry_authority_or_extends_deadline() {
    for remaining in [None, Some(Duration::from_millis(50)), Some(Duration::ZERO)] {
        let (source, transport) = source([busy()]);
        let client: Client = match remaining {
            Some(remaining) => source
                .account
                .client()
                .with_request_deadline(Instant::now() + remaining),
            None => source.account.client().clone(),
        };
        let source = AccountWorkflowContext::new(client.account_client().unwrap()).unwrap();
        assert!(checked(&source, NonZeroU64::MIN).await.is_err());
        assert_eq!(
            transport.requests.lock().unwrap().len(),
            usize::from(remaining != Some(Duration::ZERO))
        );
    }
}

#[test]
fn sdk_and_mobile_bind_the_same_payment_without_contacting_either_gateway() {
    use iroha_data_model::{
        asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
        isi::{
            AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements,
            SettlementId,
        },
    };
    use iroha_payment::mobile::PaymentConfig;
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};

    let mut client = client_with_base_url("http://127.0.0.1:1/rust/".parse().unwrap());
    client.account = ALICE_ID.clone();
    client.key_pair = ALICE_KEYPAIR.clone();
    let sdk = client.account_client().unwrap();
    let mobile = PaymentConfig {
        network_id: client.network_id,
        chain: client.chain.clone(),
        account: client.account.clone(),
        key_pair: client.key_pair.clone(),
        torii_url: "http://127.0.0.1:1/mobile/v1/".parse().unwrap(),
        api_token: None,
    }
    .bind()
    .unwrap();
    let asset: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    let intent = SettleAtomic::new(
        client.network_id,
        SettlementId::new(client.account.clone(), "payment".parse().unwrap()),
        AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
            source: AssetId::with_scope(asset, client.account, AssetBalanceScope::Global),
            recipient: BOB_ID.clone(),
            quantity: 3_u32.into(),
        }])
        .unwrap(),
        AtomicSettlementEscrows::empty(),
        NonZeroU64::new(100).unwrap(),
        Default::default(),
    );
    let request =
        NativePaymentRequest::new(intent, FeePaymentIntent::authority(Vec::new(), None)).unwrap();
    let expected = sdk.native_payment_workflow_id(&request).unwrap();
    assert_eq!(
        mobile.native_payment_workflow_id(&request).unwrap(),
        expected
    );
}
