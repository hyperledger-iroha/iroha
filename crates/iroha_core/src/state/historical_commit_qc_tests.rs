use std::num::NonZeroU64;

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    block::{BlockHeader, builder::BlockBuilder},
    consensus::{Qc, QcAggregate, VALIDATOR_SET_HASH_VERSION_V1},
};

use super::{State, World, trusted_world_commit_qc_for_block};
use crate::{
    query::store::LiveQueryStore,
    sumeragi::consensus::{PERMISSIONED_TAG, Phase, default_chain_order_hash},
};

fn commit_qc(block_hash: HashOf<BlockHeader>, height: u64) -> Qc {
    Qc {
        phase: Phase::Commit,
        subject_block_hash: block_hash,
        parent_state_root: Hash::prehashed([0; Hash::LENGTH]),
        post_state_root: Hash::prehashed([0; Hash::LENGTH]),
        height,
        view: 0,
        epoch: 0,
        chain_order_hash: default_chain_order_hash(),
        rechain_seq: 0,
        mode_tag: PERMISSIONED_TAG.to_owned(),
        highest_qc: None,
        validator_set_hash: HashOf::new(&Vec::<iroha_data_model::peer::PeerId>::new()),
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set: Vec::new(),
        aggregate: QcAggregate {
            signers_bitmap: Vec::new(),
            bls_aggregate_signature: Vec::new(),
        },
    }
}

#[test]
fn trusted_world_commit_qc_lookup_rejects_wrong_phase_height_and_hash() {
    let requested = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x41; 32]));
    let other = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x42; 32]));

    for malformed in [
        {
            let mut qc = commit_qc(requested, 7);
            qc.phase = Phase::Prepare;
            qc
        },
        commit_qc(requested, 8),
        commit_qc(other, 7),
    ] {
        let mut state = State::new_for_testing(
            World::new(),
            crate::kura::Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        state.insert_commit_qc_for_testing(requested, malformed);
        let view = state.view();
        assert!(
            trusted_world_commit_qc_for_block(&view.world, 7, requested).is_none(),
            "a malformed archive row must fail closed"
        );
    }
}

#[test]
fn core_state_and_transaction_fall_back_to_exact_world_commit_qc() {
    let block_hash = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x51; 32]));
    let expected = commit_qc(block_hash, 7);
    let mut state = State::new_for_testing(
        World::new(),
        crate::kura::Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    state.insert_commit_qc_for_testing(block_hash, expected.clone());

    assert_eq!(
        state.commit_qc_for_block(7, block_hash),
        Some(expected.clone())
    );

    let current_header = BlockHeader::new(
        NonZeroU64::new(1).expect("nonzero height"),
        None,
        None,
        None,
        0,
        0,
    );
    let current = BlockBuilder::new(current_header)
        .build_with_signature(0, crate::state::checked_keypair().private_key());
    let mut state_block = state.block(current.header());
    let transaction = state_block.transaction();
    assert_eq!(
        transaction.commit_qc_for_block(7, block_hash),
        Some(expected)
    );
}
