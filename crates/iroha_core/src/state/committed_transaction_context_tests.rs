use iroha_data_model::{isi::Log, transaction::TransactionBuilder};
use iroha_logger::Level;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

use super::*;
use crate::{kura::Kura, query::store::LiveQueryStore};

#[test]
fn committed_transaction_context_uses_canonical_entrypoint_metadata() {
    let state = State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut state_block = state.block(header);
    let mut transaction = state_block.transaction();
    let signed = TransactionBuilder::new(
        (*DEFAULT_TEST_CHAIN_ID).clone(),
        ALICE_ID.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "context".into())])
    .sign(ALICE_KEYPAIR.private_key());

    StateBlock::seed_committed_transaction_context(&mut transaction, &signed, 7);

    assert_eq!(
        transaction.tx_call_hash,
        Some(iroha_crypto::Hash::from(signed.hash_as_entrypoint()))
    );
    assert_eq!(
        transaction.current_tx_hash,
        Some(crate::tx::AcceptedTransaction::prepare_signed_metadata(&signed).signed_hash)
    );
    assert_eq!(transaction.current_entrypoint_index, Some(7));
}
