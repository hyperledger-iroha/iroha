//! Actual decoder capabilities determine ingress outcomes without package-feature assumptions.

use axum::{
    body::{Body, Bytes},
    extract::{FromRequest, Request},
    http::{StatusCode, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
};
use iroha_crypto::{Algorithm, CryptoOperation, PublicKey, UnsupportedImplementation};
use iroha_data_model::{
    account::{Account, AccountController},
    isi::{InstructionBox, Register, frame_instruction_payload, framed_instruction_payload},
    transaction::{
        FeePaymentIntent, SignedTransaction, TransactionBuilder, TransactionEntrypoint,
        signed::TransactionSignatureError,
    },
};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};
use iroha_version::codec::{DecodeVersioned, EncodeVersioned};
use norito::{codec::Encode as _, core as ncore};

use crate::utils::extractors::{
    JsonOrNoritoVersioned, SubmittedTransaction, SupportsVersionedJsonDecode,
};

const GOST: Algorithm = Algorithm::Gost3410_2012_256ParamSetA;

// The account ID commits to the controller and the authority witness carries
// unparsed bytes. Bob's explicit controller supplies one typed PublicKey while
// the existing JSON witness checks still exercise Alice's own signing material.
fn registration() -> InstructionBox {
    Register::account(Account::new((*BOB_ID).clone()).with_controller(Some(
        AccountController::single(BOB_KEYPAIR.public_key().clone()),
    )))
    .into()
}

fn signed_fixture() -> SignedTransaction {
    TransactionBuilder::new(
        "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .unwrap(),
        (*ALICE_ID).clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([registration()])
    .sign(ALICE_KEYPAIR.private_key())
}

fn retag_versioned_key(original: &[u8], tag: u8) -> Vec<u8> {
    assert_eq!(original[0], 1, "declared fixed-V1 transaction layout");
    let flags = ncore::default_encode_flags();
    let key = BOB_KEYPAIR.public_key();
    let encoded_key = key.encode();
    let (_, key_payload) = key.try_to_bytes().unwrap();
    let mut algorithm_offset = None;
    ncore::visit_binary_sequence_with_count(&encoded_key, flags, key_payload.len() + 1, |span| {
        algorithm_offset.get_or_insert(span.start);
        Ok(())
    })
    .unwrap();
    let algorithm_offset = algorithm_offset.unwrap();
    // The V1 transaction is bare after its version byte. Its registered
    // instruction has its own Norito frame. Re-encode that frame so the
    // controller parser sees the intended tag under a valid checksum.
    let instruction = registration();
    let (wire_id, frame) = framed_instruction_payload(&instruction).unwrap();
    let view = ncore::from_bytes_view(&frame).unwrap();
    assert_eq!(view.flags(), flags);
    assert_eq!(
        original[1..]
            .windows(encoded_key.len())
            .filter(|bytes| *bytes == encoded_key)
            .count(),
        1,
        "one typed key in the transaction"
    );
    let mut payload = view.as_bytes().to_vec();
    let matches = payload
        .windows(encoded_key.len())
        .enumerate()
        .filter_map(|(offset, bytes)| (bytes == encoded_key).then_some(offset))
        .collect::<Vec<_>>();
    assert_eq!(matches.len(), 1, "one typed controller key");
    payload[matches[0] + algorithm_offset] = tag;
    let replacement = frame_instruction_payload(wire_id, &payload).unwrap();
    assert_eq!(replacement.len(), frame.len());
    assert_eq!(
        ncore::from_bytes_view(&replacement).unwrap().as_bytes(),
        payload
    );
    let mut wire = original.to_vec();
    let mut offsets = original[1..]
        .windows(frame.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == frame).then_some(index + 1));
    let offset = offsets.next().expect("registration frame");
    assert!(offsets.next().is_none(), "one registration frame");
    wire[offset..offset + frame.len()].copy_from_slice(&replacement);
    wire
}

fn parser_is_missing() -> bool {
    GOST.require_implementation(CryptoOperation::ParsePublicKey)
        .is_err()
}

fn assert_retagged_key_error<T: DecodeVersioned>(wire: &[u8]) {
    let Err(iroha_version::error::Error::NoritoCodec(error)) = T::decode_all_versioned(wire) else {
        panic!("retagged Ed25519 bytes must fail GOST key decoding");
    };
    if parser_is_missing() {
        assert!(
            matches!(error, norito::Error::UnsupportedFeature(name) if name == GOST.as_static_str())
        );
    } else {
        assert!(matches!(
            &error,
            norito::Error::InvalidValue {
                context: "public key"
            }
        ));
        assert!(!matches!(error, norito::Error::UnsupportedFeature(_)));
        assert!(iroha_core::execution_attempt::crypto_public_key_decode_deferred(&error).is_none());
    }
}

async fn extract<T>(body: Vec<u8>, content_type: &'static str) -> Result<T, Response>
where
    T: DecodeVersioned + SupportsVersionedJsonDecode + 'static,
{
    let request = Request::builder()
        .header(CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
    JsonOrNoritoVersioned::<T>::from_request(request, &())
        .await
        .map(|extracted| extracted.0)
}

async fn assert_deferred(response: Response) {
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers().get("retry-after").unwrap(), "1");
    for header in [
        "x-iroha-reject-code",
        "x-iroha-transactions-accepted",
        "x-iroha-entrypoint-hash",
        "x-iroha-signed-transaction-hash",
    ] {
        assert!(response.headers().get(header).is_none(), "{header}");
    }
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let envelope: iroha_torii_shared::ErrorEnvelope = norito::decode_from_bytes(&bytes).unwrap();
    assert_eq!(envelope.code(), "transaction_admission_deferred");
    assert!(envelope.message().contains("not queued"));
    assert!(
        envelope
            .message()
            .contains("retry the unchanged signed request")
    );
}

fn assert_original_deferred(error: &crate::Error) {
    let crate::Error::TransactionAdmissionDeferred(original) = error else {
        panic!("expected local parser deferral, got {error:?}");
    };
    assert_eq!(
        original.reason(),
        ivm::error::ExecutionDeferral::CryptoImplementationUnavailable(UnsupportedImplementation {
            algorithm: GOST,
            operation: CryptoOperation::ParsePublicKey,
        })
    );
    assert!(original.decode_refusal().is_none());
    assert!(original.allocation_refusal().is_none());
}

async fn assert_retagged_response(response: Response) {
    if parser_is_missing() {
        assert_deferred(response).await;
    } else {
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(response.headers().get("retry-after").is_none());
    }
}

fn assert_actual_retagged_error(error: &crate::Error, expected_code: &str) {
    if parser_is_missing() {
        assert_original_deferred(error);
    } else {
        assert!(
            matches!(error, crate::Error::AppQueryValidation { code, .. } if *code == expected_code)
        );
    }
}

async fn assert_actual_json_outcome<T>(body: Vec<u8>)
where
    T: DecodeVersioned
        + SupportsVersionedJsonDecode
        + norito::json::JsonSerialize
        + std::fmt::Debug
        + 'static,
{
    let expected: norito::json::Value = norito::json::from_slice(&body).unwrap();
    let decoded = extract::<T>(body, "application/json").await;
    if parser_is_missing() {
        assert_deferred(decoded.unwrap_err()).await;
    } else {
        // This checks complete decoded content, not cryptographic authorization:
        // these deliberately altered signed inputs have not passed admission.
        let actual = norito::json::to_value(&decoded.unwrap()).unwrap();
        assert_eq!(&actual, expected.get("content").unwrap());
    }
}

#[tokio::test]
async fn signed_binary_retagged_key_matches_actual_parser_capability() {
    let signed = signed_fixture();
    let original = signed.encode_versioned();
    assert_eq!(
        extract::<SignedTransaction>(original.clone(), crate::utils::NORITO_MIME_TYPE)
            .await
            .unwrap(),
        signed
    );
    let unavailable = retag_versioned_key(&original, GOST as u8);
    assert_retagged_key_error::<SignedTransaction>(&unavailable);
    assert_retagged_response(
        extract::<SignedTransaction>(unavailable, crate::utils::NORITO_MIME_TYPE)
            .await
            .unwrap_err(),
    )
    .await;
}

#[tokio::test]
async fn entrypoint_binary_retagged_key_matches_actual_parser_capability() {
    let entrypoint = TransactionEntrypoint::External(signed_fixture());
    let original = entrypoint.encode_versioned();
    assert_eq!(
        extract::<TransactionEntrypoint>(original.clone(), crate::utils::NORITO_MIME_TYPE)
            .await
            .unwrap(),
        entrypoint
    );
    let unavailable = retag_versioned_key(&original, GOST as u8);
    assert_retagged_key_error::<TransactionEntrypoint>(&unavailable);
    assert_retagged_response(
        extract::<TransactionEntrypoint>(unavailable, crate::utils::NORITO_MIME_TYPE)
            .await
            .unwrap_err(),
    )
    .await;
}

fn gost_json_key() -> String {
    // Canonical varints: public-key multicodec 0x1200, 64-byte payload.
    let payload = include_str!("../../../../fixtures/account/gost256a_public_key.hex").trim();
    let literal = format!("802440{payload}");
    let encoded = norito::json::to_string(&literal).unwrap();
    let decoded = norito::json::from_str::<PublicKey>(&encoded);
    if parser_is_missing() {
        assert!(
            matches!(decoded, Err(norito::json::Error::UnsupportedFeature(name)) if name == GOST.as_static_str())
        );
    } else {
        let decoded = decoded.unwrap();
        assert_eq!(decoded.algorithm(), GOST);
        assert_eq!(decoded.to_string(), literal);
    }
    literal
}

/// The JSON of `value` with its one key literal, the carried authority
/// witness's key, replaced by `key`.
fn versioned_json_with_witness_key<T: norito::json::JsonSerialize>(
    value: &T,
    key: &str,
) -> Vec<u8> {
    let content = norito::json::to_string(value).unwrap();
    let old_key = norito::json::to_string(ALICE_KEYPAIR.public_key()).unwrap();
    let new_key = norito::json::to_string(key).unwrap();
    assert_eq!(
        content.matches(&old_key).count(),
        1,
        "one authority witness key literal"
    );
    format!(
        "{{\"version\":1,\"content\":{}}}",
        content.replace(&old_key, &new_key)
    )
    .into_bytes()
}

/// The JSON decoder reads a witness key's algorithm and bytes and decodes no
/// key (`specs/account_id_commitment.md` section 5.2), so a key whose parser
/// this build lacks decodes all the same; verification refuses it at the
/// binding (section 5.3, step W4), before step A would decode it.
async fn assert_witness_key_is_not_parsed<T>(
    body: Vec<u8>,
    transaction: impl FnOnce(&T) -> &SignedTransaction,
) where
    T: DecodeVersioned
        + SupportsVersionedJsonDecode
        + norito::json::JsonSerialize
        + std::fmt::Debug
        + 'static,
{
    let expected: norito::json::Value = norito::json::from_slice(&body).unwrap();
    let decoded = extract::<T>(body, "application/json").await.unwrap();
    assert_eq!(
        &norito::json::to_value(&decoded).unwrap(),
        expected.get("content").unwrap()
    );
    let transaction = transaction(&decoded);
    // The carried witness is the GOST key, kept as undecoded bytes; it does
    // not bind Alice's authority, so the checked accessor refuses it.
    assert_ne!(
        transaction.carried_authority_witness().encode(),
        signed_fixture().carried_authority_witness().encode()
    );
    assert!(matches!(
        transaction.bound_authority_witness(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    ));
    assert!(matches!(
        transaction.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    ));
}

#[tokio::test]
async fn a_submitted_transaction_is_canonical_only_when_it_came_as_norito() {
    async fn submit(body: Vec<u8>, content_type: &str) -> Result<SubmittedTransaction, Response> {
        let request = Request::builder()
            .header(CONTENT_TYPE, content_type)
            .body(Body::from(body))
            .unwrap();
        SubmittedTransaction::from_request(request, &()).await
    }
    let signed = signed_fixture();
    let wire = signed.encode_versioned();
    let json = versioned_json_with_witness_key(&signed, &ALICE_KEYPAIR.public_key().to_string());
    assert!(matches!(
        submit(wire.clone(), crate::utils::NORITO_MIME_TYPE).await,
        Ok(SubmittedTransaction::Canonical(decoded)) if decoded.signed() == &signed
    ));
    assert!(matches!(
        submit(json, "application/json").await,
        Ok(SubmittedTransaction::Value(value)) if *value == signed
    ));
    // A refused body is reported exactly like one of the shared typed extractor.
    for body in [Vec::new(), wire[..wire.len() - 1].to_vec(), {
        let mut trailing = wire.clone();
        trailing.push(0);
        trailing
    }] {
        let submitted = submit(body.clone(), crate::utils::NORITO_MIME_TYPE)
            .await
            .expect_err("a malformed body is refused");
        let typed = extract::<SignedTransaction>(body, crate::utils::NORITO_MIME_TYPE)
            .await
            .expect_err("a malformed body is refused");
        assert_eq!(submitted.status(), typed.status());
        assert_eq!(submitted.headers(), typed.headers());
        let [submitted, typed] = [submitted, typed]
            .map(|response| http_body_util::BodyExt::collect(response.into_body()));
        assert_eq!(
            submitted.await.unwrap().to_bytes(),
            typed.await.unwrap().to_bytes()
        );
    }
}

#[tokio::test]
async fn signed_json_witness_key_is_read_without_its_parser() {
    let signed = signed_fixture();
    let original =
        versioned_json_with_witness_key(&signed, &ALICE_KEYPAIR.public_key().to_string());
    assert_eq!(
        extract::<SignedTransaction>(original, "application/json")
            .await
            .unwrap(),
        signed
    );
    let retagged = versioned_json_with_witness_key(&signed, &gost_json_key());
    assert_witness_key_is_not_parsed::<SignedTransaction>(retagged, |signed| signed).await;
}

#[tokio::test]
async fn entrypoint_json_witness_key_is_read_without_its_parser() {
    let entrypoint = TransactionEntrypoint::External(signed_fixture());
    let original =
        versioned_json_with_witness_key(&entrypoint, &ALICE_KEYPAIR.public_key().to_string());
    assert_eq!(
        extract::<TransactionEntrypoint>(original, "application/json")
            .await
            .unwrap(),
        entrypoint
    );
    let retagged = versioned_json_with_witness_key(&entrypoint, &gost_json_key());
    assert_witness_key_is_not_parsed::<TransactionEntrypoint>(retagged, |entrypoint| {
        let TransactionEntrypoint::External(signed) = entrypoint else {
            panic!("external entrypoint expected");
        };
        signed
    })
    .await;
}

#[tokio::test]
async fn programmatic_redecode_matches_actual_parser_capability() {
    let signed = signed_fixture();
    let original = signed.encode_versioned();
    assert_eq!(
        super::decode_signed_transaction_for_ingress(&original)
            .unwrap()
            .signed()
            .hash(),
        signed.hash()
    );
    let unavailable = retag_versioned_key(&original, GOST as u8);
    let error = super::decode_signed_transaction_for_ingress(&unavailable).unwrap_err();
    assert_actual_retagged_error(&error, "invalid_transaction_payload");
    assert_retagged_response(error.into_response()).await;
    let malformed = retag_versioned_key(&original, 0xff);
    let error = super::decode_signed_transaction_for_ingress(&malformed).unwrap_err();
    assert!(matches!(
        &error,
        crate::Error::AppQueryValidation {
            code: "invalid_transaction_payload",
            ..
        }
    ));
    assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn batch_decoder_rejects_bad_second_item_without_partial_result() {
    let original = signed_fixture().encode_versioned();
    let batch = norito::to_bytes(&vec![original.clone(), original.clone()]).unwrap();
    assert_eq!(
        super::decode_transaction_batch_request(&Bytes::from(batch), 2)
            .unwrap()
            .len(),
        2
    );
    let unavailable = retag_versioned_key(&original, GOST as u8);
    let batch = norito::to_bytes(&vec![original.clone(), unavailable]).unwrap();
    let error = super::decode_transaction_batch_request(&Bytes::from(batch), 2).unwrap_err();
    assert_actual_retagged_error(&error, "invalid_transaction_batch_payload");
    if !parser_is_missing() {
        assert!(
            matches!(&error, crate::Error::AppQueryValidation { message, .. } if message.contains("item 1"))
        );
    }
    assert_retagged_response(error.into_response()).await;
    let malformed = retag_versioned_key(&original, 0xff);
    let batch = norito::to_bytes(&vec![original, malformed]).unwrap();
    let error = super::decode_transaction_batch_request(&Bytes::from(batch), 2).unwrap_err();
    assert!(
        matches!(&error, crate::Error::AppQueryValidation { code: "invalid_transaction_batch_payload", message } if message.contains("item 1"))
    );
    assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
    let mut corrupt_envelope =
        norito::to_bytes(&vec![signed_fixture().encode_versioned()]).unwrap();
    *corrupt_envelope.last_mut().unwrap() ^= 1;
    let error =
        super::decode_transaction_batch_request(&Bytes::from(corrupt_envelope), 2).unwrap_err();
    assert!(matches!(
        &error,
        crate::Error::AppQueryValidation {
            code: "invalid_transaction_batch_envelope",
            ..
        }
    ));
    assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn malformed_binary_identity_and_trailing_bytes_remain_bad_request() {
    let signed = signed_fixture();
    let original = signed.encode_versioned();
    let unknown = retag_versioned_key(&original, 0xff);
    let mut corrupt = original.clone();
    corrupt.push(0);
    for wire in [unknown, corrupt] {
        let response = extract::<SignedTransaction>(wire, crate::utils::NORITO_MIME_TYPE)
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            response.headers().get("x-iroha-reject-code").unwrap(),
            "invalid_transaction_payload"
        );
        assert!(response.headers().get("retry-after").is_none());
    }
    let original = TransactionEntrypoint::External(signed).encode_versioned();
    let unknown = retag_versioned_key(&original, 0xff);
    let mut corrupt = original.clone();
    corrupt.push(0);
    for wire in [unknown, corrupt] {
        let response = extract::<TransactionEntrypoint>(wire, crate::utils::NORITO_MIME_TYPE)
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(response.headers().get("retry-after").is_none());
    }
}

#[tokio::test]
async fn malformed_json_witness_key_does_not_become_parser_deferral() {
    let signed = signed_fixture();
    // Text that spells no key of a known algorithm fails the decoder.
    for key in ["invalid public key", "ff7f01AA"] {
        let body = versioned_json_with_witness_key(&signed, key);
        let response = extract::<SignedTransaction>(body, "application/json")
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            response.headers().get("x-iroha-reject-code").unwrap(),
            "invalid_transaction_payload"
        );
        assert!(response.headers().get("retry-after").is_none());
        let body =
            versioned_json_with_witness_key(&TransactionEntrypoint::External(signed.clone()), key);
        let response = extract::<TransactionEntrypoint>(body, "application/json")
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(response.headers().get("retry-after").is_none());
    }
    // A known algorithm's key of the wrong length decodes, since the decoder
    // checks no structure; verification refuses it at the witness structure
    // (section 5.3, step W3), not as a deferral.
    let body = versioned_json_with_witness_key(&signed, "ed0101AA");
    let decoded = extract::<SignedTransaction>(body, "application/json")
        .await
        .unwrap();
    assert!(matches!(
        decoded.verify_signature(),
        Err(TransactionSignatureError::MalformedAuthorityWitness(_))
    ));
}

#[tokio::test]
async fn request_byte_limit_precedes_known_parser_and_stays_payload_too_large() {
    let original = signed_fixture().encode_versioned();
    let wire = retag_versioned_key(&original, GOST as u8);
    let mut request = Request::builder()
        .header(CONTENT_TYPE, crate::utils::NORITO_MIME_TYPE)
        .body(Body::from(wire))
        .unwrap();
    request
        .extensions_mut()
        .insert(crate::utils::extractors::VersionedIngressLimits {
            max_body_bytes: 1,
            decode_limits: norito::DecodeLimits::new(1, 1, 1, 1, 1),
            json_decode_limits: norito::DecodeLimits::new(1, 1, 1, 1, 1),
        });
    let response = JsonOrNoritoVersioned::<SignedTransaction>::from_request(request, &())
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(response.headers().get("retry-after").is_none());
}

fn gost_i105_authority() -> String {
    let fixture: norito::json::Value = norito::json::from_str(include_str!(
        "../../../../fixtures/account/multisig_wire_v1.json"
    ))
    .unwrap();
    let literal = fixture
        .get("positive")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| {
            entry.get("name").and_then(norito::json::Value::as_str) == Some(GOST.as_static_str())
        })
        .unwrap()
        .get("i105")
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let encoded = norito::json::to_string(&literal).unwrap();
    let decoded = norito::json::from_str::<iroha_data_model::account::AccountId>(&encoded);
    if parser_is_missing() {
        assert!(
            matches!(decoded, Err(norito::json::Error::UnsupportedFeature(name)) if name == GOST.as_static_str())
        );
    } else {
        assert_eq!(decoded.unwrap().to_string(), literal);
    }
    literal
}

fn versioned_json_with_authority<T: norito::json::JsonSerialize>(
    value: &T,
    authority: &str,
) -> Vec<u8> {
    let content = norito::json::to_string(value).unwrap();
    let old_authority = norito::json::to_string(&*ALICE_ID).unwrap();
    let new_authority = norito::json::to_string(authority).unwrap();
    assert_eq!(
        content.matches(&old_authority).count(),
        1,
        "one primary authority"
    );
    format!(
        "{{\"version\":1,\"content\":{}}}",
        content.replace(&old_authority, &new_authority)
    )
    .into_bytes()
}

#[tokio::test]
async fn signed_json_primary_i105_authority_preserves_actual_parser_outcome() {
    let _chain_guard = iroha_data_model::account::address::ChainDiscriminantGuard::enter(753);
    let signed = signed_fixture();
    let body = versioned_json_with_authority(&signed, &gost_i105_authority());
    assert_actual_json_outcome::<SignedTransaction>(body).await;
    let malformed = versioned_json_with_authority(&signed, "invalid I105 authority");
    let response = extract::<SignedTransaction>(malformed, "application/json")
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response.headers().get("x-iroha-reject-code").unwrap(),
        "invalid_transaction_payload"
    );
    assert!(response.headers().get("retry-after").is_none());
}

#[tokio::test]
async fn entrypoint_json_primary_i105_authority_preserves_actual_parser_outcome() {
    let _chain_guard = iroha_data_model::account::address::ChainDiscriminantGuard::enter(753);
    let entrypoint = TransactionEntrypoint::External(signed_fixture());
    let body = versioned_json_with_authority(&entrypoint, &gost_i105_authority());
    assert_actual_json_outcome::<TransactionEntrypoint>(body).await;
    let malformed = versioned_json_with_authority(&entrypoint, "invalid I105 authority");
    let response = extract::<TransactionEntrypoint>(malformed, "application/json")
        .await
        .unwrap_err();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response.headers().get("retry-after").is_none());
}
