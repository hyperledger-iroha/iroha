//! Exact signed Core dispatch and refusal of X.509 presentations.

use super::*;
use crate::executor::attachment_custody::{
    AttachmentCustody,
    x509::tests::{planned, request as request_fixture},
};
use iroha_data_model::{
    isi::privacy::SubmitPrivacyZkX509CertificateV1,
    transaction::{
        FeePaymentIntent, SignedTransaction, TransactionBuilder, TransactionEntrypoint,
        signed_attachments::*,
    },
};

fn source(request: &SubmitPrivacyZkX509CertificateV1, proof: Vec<u8>) -> SignedTransaction {
    let mut action = planned(
        request,
        ActionInvocationBindingV1::Direct {
            instruction_index: 0,
        },
        ActionAuthorityBindingV1::TransactionAuthority,
    );
    action.attachments[0].bytes = proof;
    let mut plan = SignedAttachmentPlanV1::new();
    plan.push_action(action);
    TransactionBuilder::new(
        request.statement.context.network_id,
        ALICE_ID.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([request.clone()])
    .with_attachment_plan(plan)
    .unwrap()
    .sign(iroha_test_samples::ALICE_KEYPAIR.private_key())
}

#[test]
fn direct_x509_requires_original_owner_and_keeps_its_exact_refusal() {
    let state = governance_execution_state();
    let request = request_fixture(*state.network_id_ref(), ALICE_ID.clone());
    let signed = source(&request, vec![0xab; 128]);
    let mut block = state.block(governance_execution_header(&state));
    let mut transaction = block.transaction();
    let before = transaction.privacy_budget_for_testing();
    let plain = request
        .clone()
        .execute(&ALICE_ID, &mut transaction)
        .unwrap_err();
    // An invalid-parameter error displays only its kind; the refusal is its reason.
    assert!(
        matches!(
            &plain,
            Error::InvalidParameter(InvalidParameterError::SmartContract(reason))
                if reason.contains("original signed attachment owner")
        ),
        "{plain:?}"
    );
    crate::state::seed_committed_transaction_context(
        &mut transaction,
        &TransactionEntrypoint::External(signed.clone()),
        0,
    );
    let iroha_data_model::transaction::Executable::Instructions(instructions) =
        signed.instructions()
    else {
        panic!("direct source")
    };
    let mut custody = AttachmentCustody::new(&signed).unwrap();
    let error = crate::executor::Executor::Initial
        .execute_original_direct_instruction(
            &mut transaction,
            &ALICE_ID,
            &instructions[0],
            0,
            Some(&mut custody),
        )
        .unwrap_err();
    let unavailable =
        compiled_privacy_profile_v1(PrivacyRuntimeProtocolIdV1::IrohaZkX509StarkP256V1)
            .expect_err("X.509 has no native engine");
    assert!(matches!(
        unavailable,
        crate::privacy_profiles::CompiledPrivacyProfileErrorV1::JointSecurityReductionIncomplete { .. }
    ));
    // The validation failure displays only its kind; the refusal is in its source chain.
    let mut rendered = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        rendered.push_str(": ");
        rendered.push_str(&cause.to_string());
        source = cause.source();
    }
    assert!(rendered.contains(&unavailable.to_string()), "{rendered}");
    assert!(custody.finish().is_err());
    assert_eq!(transaction.privacy_budget_for_testing(), before);
    assert!(transaction.world.privacy_nullifiers.iter().next().is_none());
}
