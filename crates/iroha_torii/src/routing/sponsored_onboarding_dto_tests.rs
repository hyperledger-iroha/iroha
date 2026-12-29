use super::{
    AccountOnboardingPlanRequestDto, account_onboarding_receipt_signature_is_valid,
    checked_routing_fixture_keypair, onboarding_disposition_transition_allowed,
    onboarding_frames_are_ordered_subset,
};
use iroha_crypto::{Algorithm, Hash, Signature};
use iroha_data_model::{
    account::{AccountId, MultisigMember, MultisigPolicy},
    alias_setup::{AliasFramedInstructionV1, AliasPlanDispositionV1},
};
#[test]
fn plan_request_is_secret_free_and_rejects_legacy_fields() {
    let request = AccountOnboardingPlanRequestDto {
        version: AccountOnboardingPlanRequestDto::VERSION,
        alias: "merchant@banka.paynet".to_owned(),
        account_id: iroha_test_samples::ALICE_ID.to_string(),
        permissions: Vec::new(),
    };
    let encoded = norito::json::to_json(&request).unwrap();
    for forbidden in ["private_key", "token", "uaid", "identity_commitment"] {
        assert!(!encoded.contains(forbidden));
    }
    for forbidden in ["private_key", "token", "uaid", "public_key_hex"] {
        let encoded = format!(
            r#"{{"version":1,"alias":"merchant@banka.paynet","account_id":"{}","{forbidden}":"forbidden"}}"#,
            iroha_test_samples::ALICE_ID.to_string()
        );
        assert!(norito::json::from_str::<AccountOnboardingPlanRequestDto>(&encoded).is_err());
    }
}
#[test]
fn receipt_disposition_transitions_only_allow_idempotent_progress() {
    use AliasPlanDispositionV1::{Conflict, Create, NoOp, Repair};
    for live in [Create, Repair, NoOp] {
        assert!(onboarding_disposition_transition_allowed(Create, live));
    }
    assert!(onboarding_disposition_transition_allowed(Repair, Repair));
    assert!(onboarding_disposition_transition_allowed(Repair, NoOp));
    assert!(onboarding_disposition_transition_allowed(NoOp, NoOp));
    for (planned, live) in [
        (NoOp, Repair),
        (NoOp, Create),
        (Repair, Create),
        (Conflict, NoOp),
        (Create, Conflict),
    ] {
        assert!(!onboarding_disposition_transition_allowed(planned, live));
    }
}
#[test]
fn live_receipt_frames_may_only_remove_already_completed_work() {
    let frame = |wire_id: &str, byte| AliasFramedInstructionV1 {
        wire_id: wire_id.to_owned(),
        framed_payload: vec![byte],
    };
    let ensure = frame("iroha.alias.ensure", 1);
    let grant_a = frame("iroha.grant", 2);
    let grant_b = frame("iroha.grant", 3);
    let planned = vec![ensure.clone(), grant_a, grant_b.clone()];
    assert!(onboarding_frames_are_ordered_subset(
        &[ensure.clone(), grant_b.clone()],
        &planned,
    ));
    assert!(onboarding_frames_are_ordered_subset(&[], &planned));
    assert!(!onboarding_frames_are_ordered_subset(
        &[ensure, frame("nexus::EnrollFeeSponsorBeneficiary", 4)],
        &planned,
    ));
    assert!(!onboarding_frames_are_ordered_subset(
        &[grant_b, frame("iroha.alias.ensure", 1)],
        &planned,
    ));
}
#[test]
fn receipt_signature_rejects_multisig_authority_without_panicking() {
    let signer = checked_routing_fixture_keypair(
        0xa9,
        Algorithm::Ed25519,
        "derive onboarding receipt multisig fixture key",
    );
    let plan_hash = Hash::new(b"onboarding receipt multisig rejection");
    let signature = Signature::try_new(signer.private_key(), plan_hash.as_ref()).unwrap();
    let member = MultisigMember::new(signer.public_key().clone(), 1).unwrap();
    let policy = MultisigPolicy::new(1, vec![member]).unwrap();
    let authority = AccountId::new_multisig(policy);
    assert!(!account_onboarding_receipt_signature_is_valid(
        &authority, &signature, &plan_hash,
    ));
}
