use iroha_crypto::{KeyPair, SignatureOf};
use iroha_data_model::{
    ChainId,
    account::AccountId,
    block::{BlockHeader, BlockSignature},
    transaction::signed::{TransactionBuilder, TransactionResultInner},
    trigger::DataTriggerSequence,
};
use nonzero_ext::nonzero;

use super::*;
use crate::kura::Kura;

#[test]
fn block_proofs_for_entry_produce_valid_merkle_paths() {
    let kura = Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let world = World::default();
    let state = State::new_for_testing(world, Arc::clone(&kura), query);

    let keypair = crate::state::checked_keypair();
    let chain: ChainId = "block-proof-tests".parse().expect("chain id");
    let authority = AccountId::new(keypair.public_key().clone());

    let tx = TransactionBuilder::new(
        chain.clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .sign(keypair.private_key());
    let entry_hash = tx.hash_as_entrypoint();

    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let signature = BlockSignature::new(
        0,
        SignatureOf::try_from_hash(keypair.private_key(), header.hash())
            .expect("test block signing should succeed"),
    );
    let mut block = SignedBlock::presigned(signature, header, vec![tx]);
    block
        .set_transaction_results(
            Vec::new(),
            &[entry_hash],
            vec![TransactionResultInner::Ok(DataTriggerSequence::default())],
        )
        .expect("test block entrypoint hash should match payload");

    let block_arc = Arc::new(block);
    kura.store_block(Arc::clone(&block_arc))
        .expect("store block");

    {
        let mut hashes = state.block_hashes.block();
        hashes.push(block_arc.hash());
        hashes.commit();
    }

    let proofs = state
        .block_proofs_for_entry(block_arc.header().height(), entry_hash)
        .expect("proofs available");

    let entry_root = block_arc.header().merkle_root().expect("entry merkle root");
    assert_eq!(proofs.entry_root, entry_root);
    assert!(proofs.entry_proof.verify(&proofs.entry_root));

    let result_root = block_arc
        .header()
        .result_merkle_root()
        .expect("result merkle root");
    assert_eq!(proofs.result_root, Some(result_root));
    let result_proof = proofs.result_proof.expect("result proof present");
    assert!(result_proof.verify(&result_root));
}
