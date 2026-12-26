//! Exercise the mobile journal boundary with real canonical payments and a local HTTP peer.

use std::num::NonZeroU64;

use iroha_crypto::{Hash, HashOf, Signature};
use iroha_data_model::{
    NetworkId,
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, SettlementId,
    },
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::numeric::Quantity;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
use iroha_torii_shared::{ErrorDetails, ErrorEnvelope};

use super::*;
use crate::{
    client::workflow_ledger::{binding_for, decode_signed, identity_of},
    media::APPLICATION_JSON,
    mobile::{
        PaymentConfig,
        http::{compatible_capabilities_body, serve},
    },
    transaction_dispatch_error::{
        DEFINITE_DISPATCH_ROWS, SIGNED_TRANSACTION_HASH_HEADER,
        TRANSACTION_DISPATCH_OUTCOME_UNKNOWN_ENVELOPE_CODE,
        TRANSACTION_DISPATCH_OUTCOME_UNKNOWN_REJECT_CODE, TRANSACTION_ENTRYPOINT_HASH_HEADER,
    },
};

pub(in crate::mobile) fn account(url: url::Url) -> MobileAccount {
    PaymentConfig {
        network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"payment-dispatch",
        ))),
        chain: "payment-dispatch".parse().unwrap(),
        account: ALICE_ID.clone(),
        key_pair: ALICE_KEYPAIR.clone(),
        torii_url: url,
        api_token: None,
    }
    .bind_account()
    .unwrap()
}

pub(in crate::mobile) fn intent(account: &MobileAccount) -> SettleAtomic {
    let asset = AssetDefinitionId::from_uuid_bytes([
        1, 2, 3, 4, 5, 6, 0x47, 8, 0x89, 10, 11, 12, 13, 14, 15, 16,
    ])
    .unwrap();
    let movement = AtomicSettlementMovement {
        source: AssetId::with_scope(asset, account.authority.clone(), AssetBalanceScope::Global),
        recipient: BOB_ID.clone(),
        quantity: Quantity::one(),
    };
    SettleAtomic::new(
        account.network_id,
        SettlementId::new(account.authority.clone(), "mobile".parse().unwrap()),
        AtomicSettlementMovements::try_from(vec![movement]).unwrap(),
        AtomicSettlementEscrows::empty(),
        NonZeroU64::new(100).unwrap(),
        Metadata::default(),
    )
}

async fn signed(account: &MobileAccount) -> SignedStepTransaction {
    let payload = account
        .prepare(
            &intent(account),
            &FeePaymentIntent::authority(Vec::new(), None),
        )
        .unwrap();
    let bytes = norito::encode_canonical(&payload).unwrap();
    let step = account.sign(&bytes).await.unwrap();
    let tx = decode_signed(&step.signed_transaction).unwrap();
    assert_eq!(tx.payload(), &payload);
    tx.verify_signature().unwrap();
    assert_eq!(step.identity, identity_of(&tx));
    assert_eq!(
        account.identify(&step.signed_transaction).unwrap(),
        step.identity
    );
    step
}

pub(in crate::mobile) fn capabilities() -> Response<Vec<u8>> {
    Response::builder()
        .header(header::CONTENT_TYPE, APPLICATION_JSON)
        .body(compatible_capabilities_body().into_bytes())
        .unwrap()
}

#[tokio::test]
async fn journal_loser_never_posts_and_the_winner_sends_the_exact_signed_payment_once() {
    let (url, requests) = serve(vec![
        capabilities(),
        Response::builder()
            .status(StatusCode::ACCEPTED)
            .body(Vec::new())
            .unwrap(),
    ])
    .await;
    let account = account(url);
    assert_eq!(
        account.binding(),
        binding_for(&account.network_id, &account.authority).unwrap()
    );
    let step = signed(&account).await;
    let bytes = &step.signed_transaction;
    let tx = decode_signed(bytes).unwrap();
    assert_eq!(
        tx.payload().time_to_live_ms.unwrap().get(),
        u64::try_from(crate::DEFAULT_TRANSACTION_TIME_TO_LIVE.as_millis()).unwrap()
    );
    assert_eq!(
        tx.payload().nonce.is_some(),
        crate::DEFAULT_TRANSACTION_NONCE
    );
    assert_eq!(
        DispatchIdentity::for_prepared_payload(bytes, tx.hash()).unwrap(),
        DispatchIdentity::for_transaction(&tx)
    );
    drop(
        account
            .prepare_dispatch(bytes, &step.identity)
            .await
            .unwrap(),
    );
    let send = account
        .prepare_dispatch(bytes, &step.identity)
        .await
        .unwrap();
    assert_eq!(send.await, DispatchOutcome::Accepted);
    assert!(matches!(
        account.committed_outcome(&step.identity).await,
        CommittedOutcome::ReadFailed { .. }
    ));
    let requests = requests.await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].method(), Method::GET);
    assert_eq!(requests[1].method(), Method::POST);
    assert_eq!(
        requests[1].uri().path(),
        route_catalog::pipeline::TRANSACTION.path()
    );
    assert_eq!(
        requests[1].headers()[header::CONTENT_TYPE],
        APPLICATION_NORITO
    );
    assert_eq!(
        requests[1].headers()[header::ACCEPT],
        "application/x-norito, application/json;q=0.8"
    );
    assert_eq!(requests[1].body(), bytes);
}

#[tokio::test]
async fn preflight_checks_both_identities_and_authorization_before_the_http_probe() {
    let account = account("http://127.0.0.1:1".parse().unwrap());
    let step = signed(&account).await;
    let bytes = &step.signed_transaction;
    let mut mismatched = [step.identity; 2];
    mismatched[0].signed_transaction_hash[0] ^= 1;
    mismatched[1].entrypoint_hash[0] ^= 1;
    for wrong in mismatched {
        assert!(matches!(
            account.dispatch(bytes, &wrong).await,
            DispatchOutcome::NotAdmitted {
                code: WorkflowErrorCode::BindingMismatch,
                ..
            }
        ));
    }

    let tx = decode_signed(bytes).unwrap();
    let other_network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"other-payment-network",
    )));
    for (network, authority, key) in [
        (other_network, &*ALICE_ID, &*ALICE_KEYPAIR),
        (
            account.network_id,
            &*BOB_ID,
            &*iroha_test_samples::BOB_KEYPAIR,
        ),
    ] {
        let foreign =
            TransactionBuilder::new(network, authority.clone(), tx.fee_payment_intent().clone())
                .try_sign(key.private_key())
                .unwrap();
        let wire = foreign.encode_wire_v1().unwrap();
        assert_eq!(
            account.identify(&wire).unwrap_err().code,
            WorkflowErrorCode::BindingMismatch
        );
        assert!(matches!(
            account.dispatch(&wire, &identity_of(&foreign)).await,
            DispatchOutcome::NotAdmitted {
                code: WorkflowErrorCode::BindingMismatch,
                ..
            }
        ));
    }
    let invalid = TransactionBuilder::from_payload(tx.payload().clone())
        .unwrap()
        .try_build_with_signature(
            Signature::try_from_bytes(&[0x31; 64]).unwrap(),
            account.key_pair.public_key(),
        )
        .unwrap();
    assert_eq!(identity_of(&invalid), step.identity);
    let replaced_proof = invalid.encode_wire_v1().unwrap();
    assert_eq!(
        account.identify(&replaced_proof).unwrap_err().code,
        WorkflowErrorCode::BindingMismatch
    );
    assert!(matches!(
        account.dispatch(&replaced_proof, &step.identity).await,
        DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::BindingMismatch,
            ..
        }
    ));
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(matches!(
        account.dispatch(&trailing, &step.identity).await,
        DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::NonCanonicalEncoding,
            ..
        }
    ));
    let mut foreign = intent(&account);
    foreign.settlement_id = SettlementId::new(BOB_ID.clone(), "foreign".parse().unwrap());
    assert_eq!(
        account
            .prepare(&foreign, tx.fee_payment_intent())
            .unwrap_err()
            .code,
        WorkflowErrorCode::BindingMismatch
    );
}

#[tokio::test]
async fn incompatible_and_inconclusive_probes_are_local_nonadmissions() {
    for (status, code) in [
        (StatusCode::OK, WorkflowErrorCode::UnsupportedOperation),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            WorkflowErrorCode::LocalResourceUnavailable,
        ),
    ] {
        let (url, requests) = serve(vec![
            Response::builder()
                .status(status)
                .header(header::CONTENT_TYPE, APPLICATION_JSON)
                .body(b"{}".to_vec())
                .unwrap(),
        ])
        .await;
        let account = account(url);
        let step = signed(&account).await;
        assert!(matches!(
            account.dispatch(&step.signed_transaction, &step.identity).await,
            DispatchOutcome::NotAdmitted { code: actual, .. } if actual == code
        ));
        let requests = requests.await.unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method(), Method::GET);
    }
}

#[tokio::test]
async fn only_canonical_dispatch_evidence_can_establish_nonadmission() {
    let account = account("http://127.0.0.1:1".parse().unwrap());
    let step = signed(&account).await;
    let expected = verified_dispatch_identity(
        &step.signed_transaction,
        &account.network_id,
        &account.authority,
        &step.identity,
    )
    .unwrap();
    for row in DEFINITE_DISPATCH_ROWS {
        let envelope =
            ErrorEnvelope::new(row.envelope_code, "scripted").with_details(ErrorDetails {
                reject_code: row
                    .details_repeat_reject_code
                    .then(|| row.reject_code.to_owned()),
                ..ErrorDetails::default()
            });
        let mut response = Response::builder()
            .status(row.status)
            .header(header::CONTENT_TYPE, APPLICATION_JSON)
            .header("x-iroha-reject-code", row.reject_code)
            .body(norito::json::to_vec(&envelope).unwrap())
            .unwrap();
        let outcome = submission_outcome(&response, &expected);
        assert!(
            matches!(
                (row.result, outcome),
                (
                    DefiniteDispatchResult::AlreadyKnown,
                    DispatchOutcome::AlreadyKnown
                ) | (
                    DefiniteDispatchResult::Refused,
                    DispatchOutcome::Refused { .. }
                ) | (
                    DefiniteDispatchResult::Deferred,
                    DispatchOutcome::NotAdmitted {
                        code: WorkflowErrorCode::LocalResourceUnavailable,
                        ..
                    }
                )
            ),
            "{}",
            row.envelope_code
        );
        response.body_mut().push(b' ');
        assert!(matches!(
            submission_outcome(&response, &expected),
            DispatchOutcome::Ambiguous { .. }
        ));
    }
    let envelope = ErrorEnvelope::new(
        TRANSACTION_DISPATCH_OUTCOME_UNKNOWN_ENVELOPE_CODE,
        "outcome unknown",
    )
    .with_details(ErrorDetails {
        reject_code: Some(TRANSACTION_DISPATCH_OUTCOME_UNKNOWN_REJECT_CODE.into()),
        entrypoint_hash: Some(expected.entrypoint_hash.to_string()),
        tx_hash: Some(expected.signed_transaction_hash.to_string()),
        ..ErrorDetails::default()
    });
    let mut response = Response::builder()
        .status(StatusCode::SERVICE_UNAVAILABLE)
        .header(header::CONTENT_TYPE, APPLICATION_NORITO)
        .header(
            "x-iroha-reject-code",
            TRANSACTION_DISPATCH_OUTCOME_UNKNOWN_REJECT_CODE,
        )
        .header(
            TRANSACTION_ENTRYPOINT_HASH_HEADER,
            expected.entrypoint_hash.to_string(),
        )
        .header(
            SIGNED_TRANSACTION_HASH_HEADER,
            expected.signed_transaction_hash.to_string(),
        )
        .body(norito::to_bytes(&envelope).unwrap())
        .unwrap();
    assert_eq!(
        transaction_dispatch_error::classify(&response, &expected),
        Ok(Some(expected))
    );
    assert!(matches!(
        submission_outcome(&response, &expected),
        DispatchOutcome::Ambiguous { .. }
    ));
    *response.status_mut() = StatusCode::ACCEPTED;
    assert!(matches!(
        submission_outcome(&response, &expected),
        DispatchOutcome::Ambiguous { .. }
    ));
}

#[tokio::test]
async fn oversized_acknowledgement_after_post_stays_ambiguous() {
    let (url, requests) = serve(vec![
        capabilities(),
        Response::new(vec![0; TRANSACTION_SUBMISSION_RESPONSE_MAX_BYTES + 1]),
    ])
    .await;
    let account = account(url);
    let step = signed(&account).await;
    assert!(matches!(
        account
            .dispatch(&step.signed_transaction, &step.identity)
            .await,
        DispatchOutcome::Ambiguous { .. }
    ));
    let requests = requests.await.unwrap();
    assert_eq!(requests[1].body(), &step.signed_transaction);
}
