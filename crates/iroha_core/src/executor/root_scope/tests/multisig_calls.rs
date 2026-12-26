//! A by-call trigger can inherit a contract address only from its exact multisig envelope.

use super::*;
use crate::smartcontracts::isi::multisig::install_executed_fee_proposal_fixture;
use iroha_data_model::{
    prelude::Json, smart_contract::multisig_call::build_multisig_contract_call,
};
use iroha_executor_data_model::isi::multisig::{
    MultisigApprove, MultisigProposalId, MultisigProposalNonce, MultisigProposalState,
    MultisigProposalTerminalState, MultisigProposalTerminalStatus, MultisigProposalValue,
    MultisigPropose,
};
use iroha_test_samples::BOB_ID;
use std::{collections::BTreeSet, num::NonZeroU64};

fn call(tx: &StateTransaction<'_, '_>, ds: DataSpaceId, attempt: u64) -> Vec<InstructionBox> {
    let address = ContractAddress::derive(&tx.network_id, &ALICE_ID, 0, ds).unwrap();
    build_multisig_contract_call(
        &ALICE_ID,
        &address,
        &"apps_mint_request::private-scope-test".parse().unwrap(),
        "finalize_mint_request",
        &Json::new(norito::json!({ "proposal_id": "p1" })),
        &Hash::new(b"code"),
        NonZeroU64::new(attempt).unwrap(),
    )
    .unwrap()
    .instructions
}

fn nonce() -> MultisigProposalNonce {
    MultisigProposalNonce::new([7; 32]).unwrap()
}

fn proposal(account: &AccountId, instructions: Vec<InstructionBox>) -> InstructionBox {
    MultisigInstructionBox::Propose(MultisigPropose {
        proposal_nonce: nonce(),
        account: account.clone(),
        instructions,
        transaction_ttl_ms: None,
    })
    .into()
}

#[test]
fn private_scope_accepts_only_the_exact_local_call_envelope() {
    let (state, ds) = private_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    bind_scope(&mut tx, ds);
    let local = call(&tx, ds, 1000);
    let foreign = call(&tx, DataSpaceId::new(0), 1000);
    let other = call(&tx, ds, 1001);
    let mut extended = local.clone();
    extended.push(Log::new(iroha_data_model::Level::INFO, "extra".into()).into());
    ensure_instruction_scope(&proposal(&ALICE_ID, local.clone()), &BOB_ID, &mut tx).unwrap();
    for wrong in [
        local[1].clone(),
        proposal(&ALICE_ID, vec![local[1].clone()]),
        proposal(&BOB_ID, local.clone()),
        proposal(&ALICE_ID, foreign),
        proposal(&ALICE_ID, extended),
        proposal(&ALICE_ID, vec![local[0].clone(), other[1].clone()]),
    ] {
        assert!(matches!(
            ensure_instruction_scope(&wrong, &ALICE_ID, &mut tx),
            Err(ValidationFail::NotPermitted(_))
        ));
    }
}

#[test]
fn approval_reviews_the_pending_body_and_its_hash() {
    let (state, ds) = private_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    bind_scope(&mut tx, ds);
    let id = MultisigProposalId::derive(&tx.network_id, &ALICE_ID, &nonce());
    let instructions = call(&tx, ds, 1000);
    let hash = HashOf::new(&instructions);
    let pending = MultisigProposalState {
        network_id: tx.network_id,
        multisig_account_id: ALICE_ID.clone(),
        proposal_nonce: nonce(),
        proposal_id: id,
        instructions_hash: hash,
        transaction_ttl_ms: None,
        instructions,
        proposed_at_ms: 100,
        expires_at_ms: 2_000,
        approvals: BTreeSet::from([ALICE_ID.clone()]),
    };
    let key = format!("multisig/proposal/{}/{id}", HashOf::new(&ALICE_ID.clone()))
        .parse()
        .unwrap();
    tx.world
        .smart_contract_state
        .insert(key, norito::to_bytes(&pending).unwrap());
    let approval = |digest| {
        InstructionBox::from(MultisigInstructionBox::Approve(MultisigApprove::new(
            ALICE_ID.clone(),
            id,
            digest,
        )))
    };
    ensure_instruction_scope(&approval(hash), &BOB_ID, &mut tx).unwrap();
    let other = HashOf::new(&call(&tx, ds, 1001));
    assert!(ensure_instruction_scope(&approval(other), &BOB_ID, &mut tx).is_err());
}

#[test]
fn actual_trigger_needs_the_current_finalized_occurrence_and_exact_arguments() {
    let (state, ds) = private_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction_for_callback_testing();
    bind_scope(&mut tx, ds);
    let id = MultisigProposalId::derive(&tx.network_id, &ALICE_ID, &nonce());
    let instructions = call(&tx, ds, 1000);
    let execute = instructions[1].clone();
    let terminal = MultisigProposalTerminalState::new(
        ALICE_ID.clone(),
        id,
        HashOf::new(&instructions),
        MultisigProposalValue {
            network_id: tx.network_id,
            proposal_nonce: nonce(),
            proposal_id: id,
            transaction_ttl_ms: None,
            instructions,
            proposed_at_ms: 100,
            expires_at_ms: 2_000,
            approvals: BTreeSet::from([ALICE_ID.clone()]),
        },
        MultisigProposalTerminalStatus::Finalized,
        1_000,
    );
    install_executed_fee_proposal_fixture(
        &mut tx,
        &terminal,
        *Hash::new(b"approved call").as_ref(),
    )
    .unwrap();
    assert!(ensure_instruction_scope(&execute, &ALICE_ID, &mut tx).is_err());
    tx.multisig_deferred_execution_stack
        .push((ALICE_ID.clone(), id));
    ensure_instruction_scope(&execute, &ALICE_ID, &mut tx).unwrap();
    assert!(ensure_instruction_scope(&execute, &BOB_ID, &mut tx).is_err());
    let mut changed = execute
        .as_any()
        .downcast_ref::<iroha_data_model::isi::ExecuteTrigger>()
        .unwrap()
        .clone();
    changed.args = Json::new(norito::json!({ "proposal_id": "p2" }));
    assert!(ensure_instruction_scope(&changed.into(), &ALICE_ID, &mut tx).is_err());
    // A scope verdict does not grant the right to execute a missing trigger.
    assert!(
        Executor::Initial
            .execute_instruction(&mut tx, &ALICE_ID, &execute)
            .is_err()
    );
}
