//! Loopback read contracts and checks that distinguish locators from verified evidence.

use iroha_crypto::Hash;
use iroha_data_model::{
    isi::{AtomicSettlementDetails, SettlementDetails, SettlementReceipt},
    query::{SignedQuery, SingularQueryBox},
    sumeragi_finality::test_fixtures::NativeFinalityFixture,
};
use iroha_test_samples::ALICE_ID;
use iroha_torii_shared::{
    ErrorDetails, ErrorEnvelope, PIPELINE_TRANSACTION_STATUS_NOT_FOUND_CODE,
    PipelineTransactionStatus, PipelineTransactionStatusNotFoundV1,
};
use iroha_version::codec::DecodeVersioned as _;

use super::*;
use crate::mobile::{
    dispatch::{account, capabilities, intent},
    http::serve,
};

fn reply(status: StatusCode, media: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, media)
        .body(body)
        .unwrap()
}

fn missing_receipt(id: SettlementId) -> Response<Vec<u8>> {
    let envelope = ErrorEnvelope::new("query_settlement_receipt_not_found", "missing")
        .with_details(ErrorDetails {
            query_settlement_receipt_not_found: Some(id),
            ..Default::default()
        });
    reply(
        StatusCode::NOT_FOUND,
        APPLICATION_NORITO,
        norito::encode_canonical(&envelope).unwrap(),
    )
}

#[tokio::test]
async fn settlement_sends_one_signed_query_per_read_and_matches_only_its_own_absence() {
    let id = SettlementId::new(ALICE_ID.clone(), "invoice".parse().unwrap());
    let other = SettlementId::new(ALICE_ID.clone(), "other".parse().unwrap());
    let (url, replies) = serve(vec![
        capabilities(),
        missing_receipt(other.clone()),
        missing_receipt(id.clone()),
    ])
    .await;
    let source = account(url);
    assert!(matches!(
        source.settlement(&id).await,
        Err(ObservationError::Query(QueryError::Validation(ValidationFail::QueryFailed(
            QueryExecutionFail::Find(FindError::SettlementReceipt(missing)),
        )))) if missing == other
    ));
    assert!(source.settlement(&id).await.unwrap().is_none());
    let requests = replies.await.unwrap();
    assert_eq!(requests.len(), 3);
    let mut nonces = Vec::new();
    for request in &requests[1..] {
        assert_eq!(request.uri().path(), "/v1/query");
        assert_eq!(request.method(), Method::POST);
        assert_eq!(request.headers()[CONTENT_TYPE], APPLICATION_NORITO);
        assert_eq!(request.headers()[ACCEPT], ACCEPT_NORITO_PREFERRED);
        let signed = SignedQuery::decode_all_versioned(request.body()).unwrap();
        signed.verify_signature().unwrap();
        assert_eq!(signed.authority(), &source.authority);
        assert_eq!(signed.payload.network_id(), source.network_id);
        assert!(matches!(signed.request(),
            QueryRequest::Singular(SingularQueryBox::FindSettlementReceiptById(query)) if query.id == id
        ));
        nonces.push(*signed.payload.nonce());
    }
    assert_ne!(nonces[0], nonces[1]);
}

#[tokio::test]
async fn settlement_only_projects_the_singular_receipt_locator_in_its_declared_format() {
    let source = account("http://127.0.0.1/".parse().unwrap());
    let payment = intent(&source);
    let block_hash = HashOf::from_untyped_unchecked(Hash::new(b"receipt-block"));
    let receipt = SettlementReceipt {
        authority: source.authority.clone(),
        metadata: payment.metadata.clone(),
        block_height: 9,
        block_hash,
        executed_at_ms: 11,
        details: SettlementDetails::Atomic(AtomicSettlementDetails {
            movements: payment.movements.resolve().unwrap(),
            intent_hash: payment.intent_hash().unwrap(),
            escrow_ids: Vec::new(),
        }),
    };
    let value = QueryResponse::Singular(SingularQueryOutputBox::SettlementReceipt(receipt));
    for (media, body) in [
        (
            APPLICATION_NORITO,
            norito::encode_canonical(&value).unwrap(),
        ),
        (APPLICATION_JSON, norito::json::to_vec(&value).unwrap()),
    ] {
        let mut response = reply(StatusCode::OK, media, body);
        let locator = decode_settlement(&response, &payment.settlement_id)
            .unwrap()
            .unwrap();
        assert_eq!(locator.height, 9);
        assert_eq!(locator.block_hash, block_hash);
        response
            .headers_mut()
            .append(CONTENT_TYPE, media.parse().unwrap());
        assert!(decode_settlement(&response, &payment.settlement_id).is_err());
    }
    let value = QueryResponse::Singular(SingularQueryOutputBox::DomainIds(Vec::new()));
    let response = reply(
        StatusCode::OK,
        APPLICATION_NORITO,
        norito::encode_canonical(&value).unwrap(),
    );
    assert!(matches!(
        decode_settlement(&response, &payment.settlement_id),
        Err(QueryError::UnexpectedOutput(_))
    ));
}

fn absent(hash: HashOf<SignedTransaction>, scope: &str) -> Response<Vec<u8>> {
    let envelope = ErrorEnvelope::new(PIPELINE_TRANSACTION_STATUS_NOT_FOUND_CODE, "missing")
        .with_details(ErrorDetails {
            pipeline_transaction_status_not_found: Some(PipelineTransactionStatusNotFoundV1::new(
                &hash, scope,
            )),
            ..Default::default()
        });
    reply(
        StatusCode::NOT_FOUND,
        APPLICATION_JSON,
        norito::json::to_vec(&envelope).unwrap(),
    )
}

fn applied(hash: HashOf<SignedTransaction>, height: u64) -> Response<Vec<u8>> {
    let payload = PipelineTransactionStatusResponse {
        hash: hash.to_string(),
        status: PipelineTransactionStatus {
            kind: "Applied".into(),
            block_height: Some(height),
        },
        scope: "global".into(),
        resolved_from: "state".into(),
    };
    reply(
        StatusCode::OK,
        APPLICATION_JSON,
        norito::json::to_vec(&payload).unwrap(),
    )
}

#[tokio::test]
async fn carrier_binds_the_hash_scope_and_height_and_never_retries_backpressure() {
    let hash = HashOf::from_untyped_unchecked(Hash::new(b"carrier"));
    let other = HashOf::from_untyped_unchecked(Hash::new(b"other-carrier"));
    let (url, replies) = serve(vec![
        applied(other, 8),
        applied(hash, 0),
        absent(hash, "local"),
        absent(other, "global"),
        reply(StatusCode::TOO_MANY_REQUESTS, APPLICATION_JSON, Vec::new()),
        absent(hash, "global"),
        applied(hash, 8),
    ])
    .await;
    let source = account(url);
    for _ in 0..5 {
        assert!(matches!(
            source.carrier(hash).await,
            Err(ObservationError::Transport(_))
        ));
    }
    assert!(matches!(
        source.carrier(hash).await.unwrap(),
        CarrierLocation::Absent
    ));
    assert!(matches!(
        source.carrier(hash).await.unwrap(),
        CarrierLocation::Observed(Some(8))
    ));
    let requests = replies.await.unwrap();
    for request in requests {
        assert_eq!(request.method(), Method::GET);
        assert_eq!(request.uri().path(), "/v1/pipeline/transactions/status");
        assert_eq!(
            request.uri().query().unwrap(),
            format!("hash={hash}&scope=global")
        );
        assert_eq!(request.headers()[ACCEPT], APPLICATION_JSON);
    }
}

#[tokio::test]
async fn proof_retains_the_bounded_wire_until_the_worker_checks_canonicality_and_height() {
    let fixture = NativeFinalityFixture::start("payment-read");
    let proof = fixture.genesis_proof();
    let body = norito::encode_canonical(proof).unwrap();
    let mut trailing = body.clone();
    trailing.push(0);
    let (url, replies) = serve(vec![
        capabilities(),
        reply(StatusCode::OK, APPLICATION_NORITO, trailing),
        reply(StatusCode::OK, APPLICATION_JSON, body.clone()),
        reply(StatusCode::OK, APPLICATION_NORITO, body.clone()),
        reply(StatusCode::OK, APPLICATION_NORITO, body),
    ])
    .await;
    let source = account(url);
    let height = NonZeroU64::MIN;
    let malformed = source.proof(height).await.unwrap();
    assert!(matches!(
        malformed.decode_checked(),
        Err(ObservationError::Transport(error)) if matches!(
            error.downcast_ref::<crate::Error>(), Some(crate::Error::CanonicalDecode(_))
        )
    ));
    let wrong_media = source.proof(height).await.unwrap();
    assert!(matches!(
        wrong_media.decode_checked(),
        Err(ObservationError::Transport(error)) if matches!(
            error.downcast_ref::<crate::Error>(), Some(crate::Error::Decode {
                operation: "sumeragi.finality_proof.read", ..
            })
        )
    ));
    let mismatched = source.proof(NonZeroU64::new(2).unwrap()).await.unwrap();
    assert!(matches!(
        mismatched.decode_checked(),
        Err(ObservationError::CandidateMismatch)
    ));
    assert_eq!(
        &source
            .proof(height)
            .await
            .unwrap()
            .decode_checked()
            .unwrap(),
        proof
    );
    let requests = replies.await.unwrap();
    for (request, expected) in requests[1..].iter().zip([1, 1, 2, 1]) {
        assert_eq!(request.method(), Method::GET);
        assert_eq!(
            request.uri().path(),
            format!("/v1/bridge/finality/{expected}")
        );
        assert_eq!(request.headers()[ACCEPT], APPLICATION_NORITO);
    }
}
