use super::*;
use iroha_crypto::SignatureOf;
use iroha_data_model::{
    account::{AccountId, MultisigMember, MultisigPolicy},
    query::{QueryRequest, QuerySignature, SingularQueryBox, runtime::prelude::FindAbiVersion},
};
fn signed_find_abi_version(key_pair: &KeyPair) -> SignedQuery {
    let authority = AccountId::new(key_pair.public_key().clone());
    QueryRequest::Singular(SingularQueryBox::FindAbiVersion(FindAbiVersion))
        .with_authority(authority)
        .sign(key_pair)
}
const SMALL_ORDER_ED25519_SIGNATURE_R: [u8; 32] = [
    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const NONCANONICAL_ED25519_SIGNATURE_R: [u8; 32] = [
    0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];
fn signature_of_with_malformed_ed25519_r<T>(
    signature: &SignatureOf<T>,
    replacement_r: &[u8; 32],
) -> SignatureOf<T> {
    let mut payload = signature.payload().to_vec();
    payload[..replacement_r.len()].copy_from_slice(replacement_r);
    SignatureOf::from_signature(Signature::from_bytes(&payload))
}
#[test]
fn verified_signed_query_returns_authenticated_payload() {
    let key_pair = checked_routing_fixture_keypair(
        0xe3,
        Algorithm::Ed25519,
        "derive signed query fixture key",
    );
    let authority = AccountId::new(key_pair.public_key().clone());
    let signed = QueryRequest::Singular(SingularQueryBox::FindAbiVersion(FindAbiVersion))
        .with_authority(authority.clone())
        .sign(&key_pair);
    let verified = verify_signed_query_request(signed).unwrap();
    let (verified_authority, verified_request) = verified.into_parts();
    assert_eq!(verified_authority, authority);
    assert!(matches!(
        verified_request,
        QueryRequest::Singular(SingularQueryBox::FindAbiVersion(_))
    ));
}
#[test]
fn verify_signed_query_rejects_mismatched_authority() {
    let signer = checked_routing_fixture_keypair(
        0xe4,
        Algorithm::Ed25519,
        "derive signed query signer fixture key",
    );
    let other = checked_routing_fixture_keypair(
        0xe5,
        Algorithm::Ed25519,
        "derive signed query other authority fixture key",
    );
    let mut signed = signed_find_abi_version(&signer);
    signed.payload.authority = AccountId::new(other.public_key().clone());
    assert!(verify_signed_query_request(signed).is_err());
}
#[test]
fn verify_signed_query_rejects_multisig_authority_without_panicking() {
    let signer = checked_routing_fixture_keypair(
        0xe8,
        Algorithm::Ed25519,
        "derive signed query multisig fixture key",
    );
    let member = MultisigMember::new(signer.public_key().clone(), 1).unwrap();
    let policy = MultisigPolicy::new(1, vec![member]).unwrap();
    let mut malformed = signed_find_abi_version(&signer);
    malformed.payload.authority = AccountId::new_multisig(policy);
    let response = match verify_signed_query_request(malformed) {
        Ok(_) => panic!("directly signed multisig query authority must be rejected"),
        Err(error) => error.into_response(),
    };
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    verify_signed_query_request(signed_find_abi_version(&signer)).unwrap();
}
#[test]
fn verify_signed_query_rejects_malformed_ed25519_signature_r() {
    let signer = checked_routing_fixture_keypair(
        0xe6,
        Algorithm::Ed25519,
        "derive signed query malformed signature fixture key",
    );
    for (label, replacement_r) in [
        ("small-order", SMALL_ORDER_ED25519_SIGNATURE_R),
        ("noncanonical", NONCANONICAL_ED25519_SIGNATURE_R),
    ] {
        let mut invalid_signed = signed_find_abi_version(&signer);
        invalid_signed.signature = QuerySignature(signature_of_with_malformed_ed25519_r(
            &invalid_signed.signature.0,
            &replacement_r,
        ));
        let err = match verify_signed_query_request(invalid_signed) {
            Ok(_) => panic!("malformed signed query signature R must fail admission"),
            Err(err) => err,
        };
        let message = format!("{err:?}");
        assert!(
            message.contains("query signature material failed admission"),
            "{label}: {message}"
        );
    }
}
#[test]
fn verify_signed_query_rejects_malformed_mldsa_signature_lengths() {
    let signer = checked_routing_fixture_keypair(
        0xe7,
        Algorithm::MlDsa,
        "derive signed query malformed ML-DSA signature fixture key",
    );
    verify_signed_query_request(signed_find_abi_version(&signer)).unwrap();
    for label in ["truncated", "extended"] {
        let mut invalid_signed = signed_find_abi_version(&signer);
        let mut malformed_payload = invalid_signed.signature.0.payload().to_vec();
        match label {
            "truncated" => {
                malformed_payload.pop();
            }
            "extended" => malformed_payload.push(0),
            _ => unreachable!("test labels are exhaustive"),
        }
        invalid_signed.signature = QuerySignature(SignatureOf::from_signature(
            Signature::from_bytes(&malformed_payload),
        ));
        let err = match verify_signed_query_request(invalid_signed) {
            Ok(_) => {
                panic!("malformed signed query ML-DSA signature length must fail admission")
            }
            Err(err) => err,
        };
        let message = format!("{err:?}");
        assert!(message.contains("query signature material failed admission"));
    }
}
