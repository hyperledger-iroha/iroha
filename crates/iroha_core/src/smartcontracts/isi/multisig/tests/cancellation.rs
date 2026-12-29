//! Cancellation regression tests for multisig proposal quorum and pruning.

use super::*;

#[test]
fn multisig_cancel_requires_quorum_and_prunes_target_proposal() {
    let state = blank_multisig_state("multisig-cancel-prunes-target");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("cancel", "universal").unwrap();

    let (_, owner_id) = register_domain_owner(&mut state_transaction, &domain_id);

    let (_, signer1_id) = register_random_signer(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        "register signer1",
    );
    let (_, signer2_id) = register_random_signer(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        "register signer2",
    );

    let spec = test_multisig_spec(
        BTreeMap::from([(signer1_id.clone(), 1), (signer2_id.clone(), 1)]),
        2,
    );
    let multisig_id = register_multisig_account(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        &spec,
        "register multisig account",
    );

    let target_instructions: Vec<InstructionBox> = Vec::new();
    let target_hash = HashOf::new(&target_instructions);
    let target_proposal =
        MultisigPropose::new(multisig_id.clone(), target_instructions.clone(), None);
    Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &signer1_id,
            InstructionBox::from(target_proposal),
        )
        .expect("create target proposal");

    let cancel = MultisigCancel::new(multisig_id.clone(), target_hash);
    let direct_err = Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &signer1_id,
            InstructionBox::from(cancel.clone()),
        )
        .expect_err("direct cancel by signer must be rejected");
    match direct_err {
        ValidationFail::NotPermitted(message) => {
            assert!(
                message.contains("must execute as the multisig account"),
                "unexpected cancel rejection: {message}"
            );
        }
        other => panic!("unexpected direct cancel error: {other:?}"),
    }
    assert!(
        proposal_value(&state_transaction, &multisig_id, &target_hash).is_ok(),
        "target proposal should remain after rejected direct cancel"
    );

    let cancel_instructions = vec![InstructionBox::from(cancel)];
    let cancel_hash = HashOf::new(&cancel_instructions);
    let cancel_proposal = MultisigPropose::new(multisig_id.clone(), cancel_instructions, None);
    Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &signer1_id,
            InstructionBox::from(cancel_proposal),
        )
        .expect("create cancel proposal");
    Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &signer2_id,
            InstructionBox::from(MultisigApprove::new(multisig_id.clone(), cancel_hash)),
        )
        .expect("approve cancel proposal");

    assert!(
        proposal_value(&state_transaction, &multisig_id, &target_hash).is_err(),
        "target proposal should be pruned once cancel reaches quorum"
    );
    assert!(
        proposal_value(&state_transaction, &multisig_id, &cancel_hash).is_err(),
        "cancel proposal should also be pruned after execution"
    );
}
