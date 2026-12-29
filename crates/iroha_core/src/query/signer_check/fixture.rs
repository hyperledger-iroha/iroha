//! Shared exact signed native execution with fixed three-of-four BLS / RS16 test finality.
//!
//! Test-only World/frontier helpers do not prove a production consensus application-state root.
//! Caller-selected instruction bodies execute through actual Core owners; results are never forged.
use crate::{smartcontracts::Execute, state::State};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    ValidationFail,
    block::{BlockHeader, builder::BlockBuilder},
    transaction::{
        DataTriggerSequence, Executable, SignedTransaction, error::TransactionRejectionReason,
    },
};
#[cfg(test)]
use iroha_data_model::{
    account::AccountId,
    isi::InstructionBox,
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_sccp::{SccpFinalizedBlockTestFixtureV1, sccp_finalize_taira_block_test_fixture_v1};
use std::sync::Arc;
#[cfg(test)]
use std::time::Duration;

pub(crate) fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap()
}
#[cfg(test)]
pub(crate) fn sign(
    state: &Arc<State>,
    instruction: InstructionBox,
    seed: u8,
    now: u64,
) -> SignedTransaction {
    let key = key(seed);
    let mut builder = TransactionBuilder::new(
        *state.network_id_ref(),
        AccountId::new(key.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(now));
    builder
        .with_instructions([instruction])
        .try_sign(key.private_key())
        .unwrap()
}

// Execute actual typed instructions, then bind precisely their signed envelopes/results to
// the real deterministic test roster. Frontier/world helpers are explicitly test-only.
pub(crate) fn commit(
    state: &Arc<State>,
    finalized_blocks: &mut Vec<SccpFinalizedBlockTestFixtureV1>,
    now: u64,
    transactions: Vec<SignedTransaction>,
    membership: bool,
    finality: bool,
) -> Vec<bool> {
    let header = BlockHeader::new(
        ((finalized_blocks.len() + 1) as u64).try_into().unwrap(),
        state.view().latest_block_hash(),
        None,
        None,
        now,
        0,
    );
    let mut builder = BlockBuilder::new(header.clone());
    let hashes = transactions
        .iter()
        .map(SignedTransaction::hash_as_entrypoint)
        .collect::<Vec<_>>();
    let mut state_block = state.block(header);
    let mut outcomes = Vec::new();
    for transaction in transactions {
        transaction.verify_signature().unwrap();
        let Executable::Instructions(instructions) = transaction.instructions() else {
            panic!("native fixture");
        };
        let mut tx = state_block.transaction();
        let result = instructions.iter().try_for_each(|instruction| {
            instruction
                .clone()
                .execute(transaction.authority(), &mut tx)
        });
        outcomes.push(result.is_ok());
        let result = match result {
            Ok(()) => {
                tx.apply();
                Ok(DataTriggerSequence::default())
            }
            Err(error) => {
                drop(tx);
                Err(TransactionRejectionReason::Validation(
                    ValidationFail::InstructionFailed(error),
                ))
            }
        };
        builder.push_transaction(transaction);
        builder.push_result(result);
    }
    state_block.commit_world_overlay_for_testing().unwrap();
    let signed = builder
        .try_build_with_signature(0, key(0xFE).private_key())
        .unwrap();
    let finalized = sccp_finalize_taira_block_test_fixture_v1(&signed, finalized_blocks.last());
    let proof = &finalized.proof().finality_artifact;
    assert_eq!(proof.height_context.roster.len(), 4);
    assert_eq!(proof.commit_qc.signers.len(), 3);
    assert_eq!(
        proof.height_context.da_layout.encoding,
        iroha_data_model::block::consensus_v2::PayloadEncoding::ReedSolomon16
    );
    proof.verify().unwrap();
    state.kura().store_block(Arc::new(signed.clone())).unwrap();
    state.append_committed_block_header_for_tests(signed.header());
    if membership {
        state.record_committed_entrypoints_for_tests(
            hashes,
            (proof.height as usize).try_into().unwrap(),
        );
    }
    if finality {
        let receipt = state.kura().store_v2_finality_artifact(proof).unwrap();
        assert_eq!(receipt.height(), proof.height);
        assert_eq!(receipt.block_hash(), signed.hash());
    }
    finalized_blocks.push(finalized);
    outcomes
}
