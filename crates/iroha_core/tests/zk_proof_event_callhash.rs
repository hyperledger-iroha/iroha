//! Verify that `ProofEvent::{Verified,Rejected}` carry the transaction `call_hash`.

#![cfg(feature = "zk-tests")]
use iroha_core::{
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_core_zk::{
    ZK_BACKEND_NATIVE_PIPA_R,
    confidential_v2::{
        CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID, CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1,
        confidential_transfer_v2_vk_record,
    },
};
use iroha_data_model::{
    events::{
        EventBox,
        data::{prelude::*, proof::ProofEvent},
    },
    isi::{verifying_keys::RegisterVerifyingKey, zk::VerifyProof},
    prelude::*,
    proof::{ProofAttachment, ProofBox, VerifyingKeyId},
    zk::{BackendTag, OpenVerifyEnvelope},
};
use iroha_executor_data_model::permission::governance::CanManageVerifyingKeys;

#[test]
fn proof_event_includes_call_hash() {
    let (authority_id, kp) = iroha_test_samples::gen_account_in("zkd");
    let account = Account::new(authority_id.clone()).build(&authority_id);
    let mut config = TestChainConfig::new(World::with([], [account], []), 1_000);
    let genesis = AccountId::new(config.genesis_key.public_key().clone());

    // An unsupported backend fails admission before a proof event can be emitted.
    // Use an admitted envelope and key with a body the verifier will reject.
    let id = VerifyingKeyId::new(ZK_BACKEND_NATIVE_PIPA_R, "proof_event_vk");
    let record = confidential_transfer_v2_vk_record("proof_event_vk", 1)
        .expect("compiled native transfer key");
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::NativePipaRPasta,
        CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        iroha_core_zk::hash_vk(record.key.as_ref().expect("compiled key bytes")),
        CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1.to_vec(),
        vec![1],
    );
    config.genesis_instructions = vec![
        Grant::account_permission(Permission::from(CanManageVerifyingKeys), genesis).into(),
        RegisterVerifyingKey {
            id: id.clone(),
            record,
        }
        .into(),
    ];
    let mut chain = CertifiedTestChain::start(config).expect("signed genesis with verifying key");
    let proof = ProofBox::new(
        ZK_BACKEND_NATIVE_PIPA_R.into(),
        norito::to_bytes(&envelope).expect("encode proof envelope"),
    );
    let attach = ProofAttachment::new_ref(ZK_BACKEND_NATIVE_PIPA_R.into(), proof, id);
    let tx = chain.sign(&kp, [VerifyProof::new(attach).into()], 2_000);
    let tx_call_hash = tx.hash_as_entrypoint();
    assert_eq!(chain.commit(vec![tx]), vec![true]);
    let events = chain.take_events().expect("published proof events");
    // Find a Proof::Rejected event and assert call_hash was set
    let mut found = None;
    for ev in events {
        if let EventBox::Data(data) = ev
            && let DataEvent::Proof(ProofEvent::Rejected(r)) = data.as_ref()
        {
            found = Some(r.clone());
            break;
        }
    }
    let r = found.expect("proof rejected event present");
    let ch = r.call_hash.expect("call_hash present in proof event");
    assert_eq!(
        hex::encode(ch),
        hex::encode(iroha_crypto::Hash::from(tx_call_hash).as_ref())
    );
}
