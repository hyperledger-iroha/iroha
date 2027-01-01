use std::num::NonZeroU64;

use iroha_data_model::{
    account::AccountId,
    bridge::SccpNetworkV1,
    transaction::{Executable, ExecutableBatchItem, TransactionBuilder},
};
use iroha_sccp::light_client::{bsc::BscLcAdvanceV1, proof::SccpLcAdvanceV1};

use super::*;
use crate::smartcontracts::isi::sccp::test_support::{
    SampleInstructions, sample_signed_transaction,
};

fn transaction(instructions: Vec<InstructionBox>) -> TransactionEntrypoint {
    executable(Executable::Instructions(instructions.into()))
}

fn executable(executable: Executable) -> TransactionEntrypoint {
    let key_pair =
        iroha_crypto::KeyPair::try_from_seed(vec![0x31; 32], iroha_crypto::Algorithm::Ed25519)
            .expect("deterministic seed");
    TransactionEntrypoint::External(
        TransactionBuilder::new(
            iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new([0x31; 32])),
            ),
            AccountId::new(key_pair.public_key().clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_executable(executable)
        .sign(key_pair.private_key()),
    )
}

fn advance() -> AdvanceSccpLightClientV1 {
    AdvanceSccpLightClientV1 {
        network: SccpNetworkV1::BscMainnet,
        expected_state_hash: None,
        advance: SccpLcAdvanceV1::Bsc(BscLcAdvanceV1 { steps: Vec::new() })
            .to_bytes()
            .expect("bounded advance"),
    }
}

fn advances(count: usize) -> TransactionEntrypoint {
    transaction(vec![advance().into(); count])
}

/// Limits that leave room for `count` of the advances above in one block, and for `per_tx` in
/// one transaction.
fn limits(per_tx: u64, count: u64) -> VerifierLimits {
    let bytes = advance().advance.len() as u64;
    VerifierLimits {
        max_proof_bytes_per_transaction: NonZeroU64::new(per_tx * bytes).expect("room"),
        max_proof_bytes_per_block: NonZeroU64::new(count * bytes).expect("room"),
        ..VerifierLimits::default()
    }
}

#[test]
fn work_beyond_the_block_waits_with_everything_behind_it() {
    // One transaction's worth is kept for keeper advances, which leaves room for four.
    let limits = limits(3, 7);
    let mut budget = SccpVerifierBudgetV1::new(&limits);
    assert!(budget.admit(&advances(3), None));
    assert!(
        !budget.admit(&advances(2), None),
        "two more advances exceed the block"
    );
    assert!(
        !budget.admit(&advances(1), None),
        "smaller work must not pass the one that waits"
    );
    assert!(
        budget.admit(
            &TransactionEntrypoint::External(sample_signed_transaction()),
            None
        ),
        "ordinary transactions are not paced"
    );
    let mut next = SccpVerifierBudgetV1::new(&limits);
    assert!(next.admit(&advances(2), None), "the next block has room");
    assert!(next.admit(&advances(2), None), "up to the exact limit");
    assert!(!next.admit(&advances(1), None));
}

#[test]
fn the_instructions_of_a_batch_take_their_share() {
    let limits = limits(3, 6);
    let batch = |count| {
        let item = ExecutableBatchItem::Instruction(advance().into());
        executable(Executable::Batch(vec![item; count].into()))
    };
    let mut budget = SccpVerifierBudgetV1::new(&limits);
    assert!(budget.admit(&batch(2), None));
    assert!(!budget.admit(&batch(2), None), "only one more would fit");
    let mut next = SccpVerifierBudgetV1::new(&limits);
    assert!(next.admit(&batch(2), None));
    assert!(
        !next.admit(&advances(2), None),
        "both forms share one budget"
    );
}

#[test]
fn transactions_that_no_block_can_execute_do_not_wait() {
    let limits = limits(2, 6);
    let mut budget = SccpVerifierBudgetV1::new(&limits);
    assert!(
        budget.admit(&advances(3), None),
        "more than one transaction may carry"
    );
    // It took no share.
    assert!(budget.admit(&advances(2), None));
    assert!(budget.admit(&advances(2), None));
    assert!(!budget.admit(&advances(1), None));
}

#[test]
fn paid_proofs_leave_room_for_keeper_advances() {
    let keeper = |network| Some(SccpExemptClassV1::KeeperAdvance { network });
    let bsc = keeper(SccpNetworkV1::BscMainnet);
    let ethereum = keeper(SccpNetworkV1::EthereumMainnet);
    let limits = limits(2, 6);
    let mut budget = SccpVerifierBudgetV1::new(&limits);
    for _ in 0..2 {
        assert!(budget.admit(&advances(2), None));
    }
    for class in [None, Some(SccpExemptClassV1::SelfClaim)] {
        assert!(!budget.admit(&advances(1), class), "the rest is kept");
    }
    assert!(budget.admit(&advances(2), bsc), "whatever waits before it");
    assert!(!budget.admit(&advances(1), ethereum), "the block is full");
    // Advances may use the whole block, and the others then get what they left.
    let mut budget = SccpVerifierBudgetV1::new(&limits);
    assert!(budget.admit(&advances(2), bsc));
    assert!(budget.admit(&advances(2), ethereum));
    assert!(budget.admit(&advances(2), None));
    assert!(!budget.admit(&advances(1), None));
}

#[test]
fn the_kept_share_never_shuts_out_other_transactions() {
    for (transaction, block, ordinary) in [(2, 8, 6), (2, 4, 2), (2, 3, 2), (2, 2, 2), (4, 2, 2)] {
        let limits = limits(transaction, block);
        let share = ordinary_limits(&limits);
        let one = advance().advance.len() as u64;
        assert_eq!(share.max_proof_bytes_per_block.get(), ordinary * one);
        assert_eq!(
            share.max_proof_bytes_per_transaction,
            limits.max_proof_bytes_per_transaction
        );
        assert_eq!(share.max_proofs_per_block, limits.max_proofs_per_block);
    }
    let limits = VerifierLimits::default();
    let share = ordinary_limits(&limits);
    assert_eq!(
        share.max_bls_vote_attestations_per_block.get(),
        limits.max_bls_vote_attestations_per_block.get()
            - limits.max_bls_vote_attestations_per_transaction.get()
    );
}

#[test]
fn every_source_chain_verification_is_foreseen() {
    let proof = |instruction: InstructionBox| {
        calls(&transaction(vec![instruction])).any(|call| matches!(call, Call::Proof(_)))
    };
    assert!(proof(SampleInstructions::inbound().into()));
    assert!(proof(SampleInstructions::void().into()));
    assert!(proof(SampleInstructions::rotation().into()));
    assert!(proof(SampleInstructions::forged_mint().into()));
    assert!(verifies(&advances(1)));
    assert!(!verifies(&advances(0)));
    let bundle = transaction(vec![advance().into(), SampleInstructions::inbound().into()]);
    assert!(matches!(
        calls(&bundle).collect::<Vec<_>>()[..],
        [Call::Advance(_), Call::Proof(_)]
    ));
    assert!(matches!(
        calls(&transaction(vec![
            SampleInstructions::equivocation().into()
        ]))
        .next(),
        Some(Call::Evidence(_, _))
    ));
    assert_eq!(
        calls(&transaction(vec![SampleInstructions::settle().into()])).count(),
        0
    );
}
