//! Torii tests for protected-namespaces GET/POST endpoints.
//!
//! POST drafts one `SetParameter` transaction and changes no State. The policy that GET reads
//! changes only when an account holding `CanSetParameters` signs the draft and a block commits it.
#![cfg(all(feature = "app_api", feature = "ws_integration_tests"))]
#![allow(unexpected_cfgs, clippy::redundant_closure_for_method_calls)]
use axum::response::IntoResponse;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use http_body_util::BodyExt as _;
use iroha_core::{
    state::{State, World},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::KeyPair;
use iroha_data_model::{
    Registrable as _,
    account::{Account, AccountId},
    isi::{Grant, InstructionBox, SetParameter, decode_instruction_from_pair},
    parameter::{CustomParameterId, Parameter, custom::CustomParameter},
    transaction::{Executable, SignedTransaction, TransactionBuilder, TransactionPayload},
};
use iroha_executor_data_model::permission::parameter::CanSetParameters;
use iroha_primitives::time::TimeSource;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};
use norito::{json, json::Value};
use std::sync::Arc;
/// A chain after its signed genesis on which Alice, and not Bob, may set parameters.
pub(crate) fn governed_chain() -> CertifiedTestChain {
    let world = World::with(
        [],
        [&*ALICE_ID, &*BOB_ID].map(|id| Account::new(id.clone()).build(id)),
        [],
    );
    let now = TimeSource::new_system().get_unix_time().as_millis();
    let mut config = TestChainConfig::new(world, u64::try_from(now).expect("fixture time fits"));
    config.genesis_instructions =
        vec![Grant::account_permission(CanSetParameters, ALICE_ID.clone()).into()];
    CertifiedTestChain::start(config).expect("signed fixture genesis")
}
/// GET response while no policy is set.
pub(crate) fn unset() -> Value {
    json!({ "found": false, "namespaces": [] })
}
/// GET response once the drafted policy is committed.
pub(crate) fn protected() -> Value {
    json!({ "found": true, "namespaces": ["apps", "system"] })
}
/// Check the whole POST response for `apps` and `system`, and return the drafted instruction.
pub(crate) fn drafted_instruction(draft: &Value) -> InstructionBox {
    let fields = draft.as_object().expect("draft object");
    assert_eq!(
        fields.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "namespace_count",
            "ok",
            "signable_transaction_b64",
            "submitted",
            "tx_instructions"
        ]
    );
    assert_eq!(draft["ok"], json!(true));
    assert_eq!(draft["namespace_count"].as_u64(), Some(2));
    assert_eq!(draft["submitted"], json!(false));
    let instructions = draft["tx_instructions"].as_array().expect("drafted list");
    let [drafted] = instructions.as_slice() else {
        panic!("one drafted instruction, got {instructions:?}");
    };
    let payload = hex::decode(drafted["payload_hex"].as_str().expect("draft payload"))
        .expect("hexadecimal instruction bytes");
    let instruction =
        decode_instruction_from_pair(drafted["wire_id"].as_str().expect("wire ID"), &payload)
            .expect("decode the drafted instruction");
    let expected = SetParameter::new(Parameter::Custom(CustomParameter::new(
        CustomParameterId::new("gov_protected_namespaces".parse().expect("parameter name")),
        json!(["apps", "system"]),
    )));
    assert_eq!(instruction, InstructionBox::from(expected));
    instruction
}
/// Sign the exact transaction payload that a draft requested with `authority` returned.
fn sign_draft(draft: &Value, authority: &AccountId, key_pair: &KeyPair) -> SignedTransaction {
    let instruction = drafted_instruction(draft);
    let bytes = BASE64_STANDARD
        .decode(
            draft["signable_transaction_b64"]
                .as_str()
                .expect("signable payload"),
        )
        .expect("decode signable payload");
    let payload: TransactionPayload = norito::core::with_payload_ctx(&bytes, || {
        norito::codec::Decode::decode(&mut std::io::Cursor::new(bytes.as_slice()))
            .expect("decode transaction payload")
    });
    assert_eq!(&payload.authority, authority);
    assert_eq!(payload.instructions, Executable::from([instruction]));
    TransactionBuilder::from_payload(payload)
        .expect("ordinary signable payload")
        .sign(key_pair.private_key())
}
async fn body(response: impl IntoResponse) -> Value {
    let bytes = response
        .into_response()
        .into_body()
        .collect()
        .await
        .expect("read body")
        .to_bytes();
    json::from_slice(&bytes).expect("json parse")
}
async fn read(state: &Arc<State>) -> Value {
    body(
        iroha_torii::handle_gov_protected_get(state.clone())
            .await
            .expect("read the policy"),
    )
    .await
}
async fn draft(state: &Arc<State>, authority: &AccountId) -> Value {
    let request = iroha_torii::ProtectedNamespacesDto {
        namespaces: vec!["apps".to_owned(), "system".to_owned()],
        authority: Some(authority.to_string()),
    };
    body(
        iroha_torii::handle_gov_protected_set(
            state.clone(),
            iroha_torii::MaybeTelemetry::disabled(),
            iroha_torii::NoritoJson(request),
        )
        .await
        .expect("draft the policy"),
    )
    .await
}
#[tokio::test]
async fn protected_namespaces_get_post_cycle() {
    let mut chain = governed_chain();
    let state = chain.state().clone();
    assert_eq!(read(&state).await, unset());
    let for_bob = draft(&state, &BOB_ID).await;
    let for_alice = draft(&state, &ALICE_ID).await;
    // A draft writes nothing: no block and no policy.
    assert_eq!(state.committed_height(), 1);
    assert_eq!(read(&state).await, unset());
    // The signed draft takes the ordinary permission check.
    let refused = sign_draft(&for_bob, &BOB_ID, &BOB_KEYPAIR);
    assert_eq!(chain.commit(vec![refused]), vec![false]);
    assert_eq!(read(&state).await, unset());
    let accepted = sign_draft(&for_alice, &ALICE_ID, &ALICE_KEYPAIR);
    assert_eq!(chain.commit(vec![accepted]), vec![true]);
    assert_eq!(read(&state).await, protected());
}
