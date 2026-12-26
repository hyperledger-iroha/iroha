//! Native producer of the signed contract call that the JavaScript SDK decodes.
//!
//! `javascript/iroha_js/test/fixtures/native_contract_call_commitments_v1.json` is exactly
//! what this module prints for the transaction built here. A changed transaction, contract
//! invocation, fee, metadata or witness layout fails this test, and the failure shows the
//! complete new file. Replace the fixture only for an intended layout change, together with
//! the byte offsets that `test/transactionCodec.contractCall.test.js` reads from it.

use core::{num::NonZeroU64, time::Duration};

use base64::Engine as _;
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, PrivateKey};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    asset::AssetDefinitionId,
    transaction::{
        Executable, FeeChargeKind, FeeChargeLimit, FeePaymentIntent, SignedTransaction,
        TransactionBuilder,
        executable::{ContractArgumentRecord, ContractInvocation},
    },
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::{json::Json, numeric::Quantity};
use iroha_version::codec::{DecodeVersioned, EncodeVersioned};

const FIXTURE: &str = include_str!(
    "../../../javascript/iroha_js/test/fixtures/native_contract_call_commitments_v1.json"
);
/// Address prefix under which the SDK displays the authority. The wire does not carry it.
const NETWORK_PREFIX: u16 = 753;
/// Public test key, never used outside fixtures.
const SIGNING_KEY: [u8; 32] = [7; 32];
const GENESIS_HASH: [u8; 32] =
    hex_literal::hex!("32c903e5b3497e34c2b844ebfe8a39c19e6cf8f95d44c1ffb8ba9dcb42f91149");
const FEE_ASSET: [u8; 16] = hex_literal::hex!("b2ea381c44624b17981bc4da69cd1134");
const CODE_HASH: [u8; 32] =
    hex_literal::hex!("6afb5b0322bdd4dd575a59a7c95d85827315255e0bc6c5dd04cf590646b86f81");
const CONTRACT: &str = "irohac1qyqqqqqqqqqqqzvckkxea8aku5l2mamjst867etaqurmazcgs345n";
const ENTRYPOINT: &str = "create_request";

fn signed_contract_call() -> SignedTransaction {
    let signer = KeyPair::from(
        PrivateKey::from_bytes(Algorithm::Ed25519, &SIGNING_KEY).expect("fixture signing key"),
    );
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
        GENESIS_HASH,
    )));
    let fee = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            AssetDefinitionId::from_uuid_bytes(FEE_ASSET).expect("fixture fee asset"),
            Quantity::from(1_u32),
        )],
        NonZeroU64::new(1_000_000),
    );
    let mut metadata = Metadata::default();
    for (key, value) in [
        ("contract_address", Json::new(CONTRACT)),
        ("contract_alias", Json::new("reviewed_artifact::niue")),
        ("contract_code_hash", Json::new(hex::encode(CODE_HASH))),
        ("contract_entrypoint", Json::new(ENTRYPOINT)),
        (
            "contract_payload",
            Json::from(norito::json!({"amount": "3", "proposal_id": "case-1"})),
        ),
    ] {
        metadata.insert(key.parse().expect("fixture metadata key"), value);
    }
    let mut builder =
        TransactionBuilder::new(network, AccountId::new(signer.public_key().clone()), fee)
            .with_executable(Executable::ContractCall(ContractInvocation::new(
                CONTRACT.parse().expect("fixture contract address"),
                Hash::prehashed(CODE_HASH),
                ENTRYPOINT.to_owned(),
                Some(ContractArgumentRecord::try_new(vec![1, 2, 3]).expect("fixture arguments")),
            )))
            .with_metadata(metadata);
    builder.set_creation_time(Duration::from_millis(1_000));
    builder.set_ttl(Duration::from_secs(300));
    builder.sign(signer.private_key())
}

#[test]
fn javascript_contract_call_fixture_is_the_native_signed_transaction() {
    let transaction = signed_contract_call();
    transaction.verify_signature().expect("native signature");
    let wire = transaction.encode_versioned();
    let hash = hex::encode(transaction.hash_as_entrypoint().as_ref());
    let bytes = base64::engine::general_purpose::STANDARD.encode(&wire);
    let expected = format!(
        "{{\n  \"networkPrefix\": {NETWORK_PREFIX},\n  \"transactionHashHex\": \"{hash}\",\n  \
         \"signedTransactionBytesBase64\": \"{bytes}\"\n}}\n"
    );
    assert_eq!(FIXTURE, expected, "the native fixture is now:\n{expected}");

    let decoded = SignedTransaction::decode_all_versioned(&wire).expect("canonical native wire");
    assert_eq!(decoded, transaction);
    assert_eq!(decoded.encode_versioned(), wire);
}
