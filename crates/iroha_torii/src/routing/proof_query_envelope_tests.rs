use super::{ProofFindByIdQueryDto, signed_find_proof_by_id};
use base64::Engine as _;
use iroha_data_model::{
    account::AccountId,
    query::{QueryRequest, executor::prelude::FindParameters, prelude::SingularQueryBox},
};
use iroha_version::codec::EncodeVersioned as _;
#[test]
fn proof_query_envelope_rejects_other_signed_query_variants() {
    let key_pair = super::checked_routing_fixture_keypair(
        0x51,
        iroha_crypto::Algorithm::Ed25519,
        "derive proof query envelope fixture signer",
    );
    let authority = AccountId::new(key_pair.public_key().clone());
    let signed = QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters))
        .with_authority(authority)
        .sign(&key_pair);
    let dto = ProofFindByIdQueryDto {
        signed_query_b64: base64::engine::general_purpose::STANDARD
            .encode(signed.encode_versioned()),
    };
    assert!(signed_find_proof_by_id(&dto).is_err());
}
